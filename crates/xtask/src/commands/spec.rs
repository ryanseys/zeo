//! `cargo xtask spec` -- ruby/spec through zeo, held to a list of known
//! failures.
//!
//! zeo's own corpus is programs zeo's authors chose, so it passes almost
//! completely while ruby/spec still finds bugs. This runs the suite ruby
//! itself is held to, one zeo process per spec file, and compares the result
//! with the lists under `test/spec/`. A failure the list does not name is a
//! regression, and fails the run. A failure the list names and zeo no longer
//! has is reported and does not fail: when several branches fix examples at
//! once, each would otherwise break the others. Until somebody records it,
//! that pass is one nothing guards.
//!
//! # The lists
//!
//! One file per spec directory (`test/spec/core/array.txt`), so work on two
//! classes edits two files. Under each spec file's name, one indented row per
//! example:
//!
//! ```text
//! first_spec.rb
//!   Array#first raises a TypeError if the passed argument is not numeric
//!   ~ Array#first an example whose answer changes from run to run
//! hash_spec.rb
//!   ! does not finish
//! ```
//!
//! A `~` row is allowed to pass or fail. `! does not finish` is a file that
//! crashes zeo or runs out of time; every example in it counts as failing,
//! and `~!` is one that finishes on some runs. Shared examples repeat a
//! description, and then the rows repeat with it.
//!
//! The lists are recorded on Linux, where CI runs them.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::tempdir::Scratch;
use crate::vendor::Pin;
use crate::{Error, root, root_join};

const USAGE: &str = "\
usage: cargo xtask spec [<path>...] [options]

Runs ruby/spec through zeo and compares the failures with the known ones
under test/spec/. A path is a directory or a file of the suite: `language`,
`core/array`, `core/array/first_spec.rb`. The default is `language core`.

  --write            record this run's failures as the known ones
  --runs <n>         run each file n times. With --write, an example whose
                     answer changes between the runs is recorded as unstable
  --from <file>      instead of running anything, take the results from a file
                     --results wrote, or from the log of a CI job that ran
                     this (repeatable: CI runs four shards)
  --results <file>   write what this run saw, for --from
  --shard <i>/<n>    run only every nth file, starting at the ith
  --jobs <n>         spec files at once. Default: one per CPU
  --timeout <secs>   bound on one file. Default: 180
  --ruby <path>      run a real ruby in zeo's place, to see what it answers.
                     Compares with nothing
  -v, --verbose      print why each new failure failed, in full

ZEO_BIN names the zeo to run; without it, a release build is made first.
";

const DRIVER: &str = include_str!("spec_driver.rb");
const LOCK: &str = "crates/xtask/ruby-spec.lock";
const LISTS: &str = "test/spec";
const DEFAULT_PATHS: &[&str] = &["language", "core"];
/// What a file's row says when zeo never got to the end of it.
const UNFINISHED: &str = "does not finish";
/// A spec that allocates without end is a finding, not a dead machine.
const MAX_RSS: u64 = 2 << 30;

struct Options {
    paths: Vec<String>,
    write: bool,
    runs: usize,
    from: Vec<PathBuf>,
    results: Option<PathBuf>,
    shard: Option<(usize, usize)>,
    jobs: usize,
    timeout: Duration,
    ruby: Option<PathBuf>,
    verbose: bool,
}

/// One example that did not pass: its description, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Failure {
    name: String,
    why: String,
}

/// What one run of one spec file did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FileRun {
    examples: usize,
    failures: Vec<Failure>,
    /// Why the file did not get to its end, when it did not.
    unfinished: Option<String>,
}

pub fn run(args: &[String]) -> Result<(), Error> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{USAGE}");
        return Ok(());
    }
    let opts = parse(args)?;
    let mut runs: Vec<BTreeMap<String, FileRun>> = Vec::new();
    if opts.from.is_empty() {
        let suite = fetch_suite()?;
        let files = select(&suite, &opts)?;
        let engine = match &opts.ruby {
            Some(ruby) => ruby.clone(),
            None => crate::build_zeo()?,
        };
        // Every spec runs with the suite as its working directory.
        let engine = std::fs::canonicalize(&engine)
            .map_err(|e| Error::new(format!("spec: {}: {e}", engine.display())))?;
        for _ in 0..opts.runs {
            runs.push(run_files(&suite, &engine, &files, &opts)?);
        }
    } else {
        let mut all = BTreeMap::new();
        let mut findings = Vec::new();
        for path in &opts.from {
            let text = std::fs::read_to_string(path)
                .map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
            if text.starts_with('{') {
                all.extend(read_results(path, &text)?);
            } else {
                findings.extend(read_log(&text));
            }
        }
        if !findings.is_empty() {
            if !opts.write || !all.is_empty() {
                return Err(Error::new(
                    "spec: a log says only how a run differed from the list, so it is for \
                     --write, and not together with a results file",
                ));
            }
            findings.retain(|f| opts.paths.iter().any(|p| covers(p, &f.file)));
            return apply(findings);
        }
        all.retain(|file, _| opts.paths.iter().any(|p| covers(p, file)));
        runs.push(all);
    }
    if let Some(path) = &opts.results {
        write_results(path, &runs[0])?;
    }
    summarize(&runs[0]);
    if opts.ruby.is_some() {
        report_every_failure(&runs[0]);
        return Ok(());
    }
    if opts.write {
        return record(&runs);
    }
    compare(&runs, &opts)
}

fn parse(args: &[String]) -> Result<Options, Error> {
    let mut opts = Options {
        paths: Vec::new(),
        write: false,
        runs: 1,
        from: Vec::new(),
        results: None,
        shard: None,
        jobs: std::thread::available_parallelism().map_or(4, std::num::NonZero::get),
        // The files that load RubyGems compile for about a minute on a CI runner.
        timeout: Duration::from_secs(180),
        ruby: None,
        verbose: false,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| Error::new(format!("spec: {arg} needs a value\n\n{USAGE}")))
        };
        match arg.as_str() {
            "--write" => opts.write = true,
            "--verbose" | "-v" => opts.verbose = true,
            "--runs" => opts.runs = positive(value()?)?,
            "--from" => opts.from.push(PathBuf::from(value()?)),
            "--results" => opts.results = Some(PathBuf::from(value()?)),
            "--jobs" => opts.jobs = positive(value()?)?,
            "--timeout" => opts.timeout = Duration::from_secs(positive(value()?)? as u64),
            "--ruby" => opts.ruby = Some(PathBuf::from(value()?)),
            "--shard" => {
                let text = value()?;
                let (i, n) = text
                    .split_once('/')
                    .ok_or_else(|| Error::new(format!("spec: {text:?} is not <i>/<n>")))?;
                let (i, n) = (positive(i)?, positive(n)?);
                if i > n {
                    return Err(Error::new(format!("spec: there is no shard {i} of {n}")));
                }
                opts.shard = Some((i, n));
            }
            flag if flag.starts_with('-') => {
                return Err(Error::new(format!(
                    "spec: unknown option {flag:?}\n\n{USAGE}"
                )));
            }
            path => opts.paths.push(path.trim_end_matches('/').to_string()),
        }
    }
    if opts.paths.is_empty() {
        opts.paths = DEFAULT_PATHS.iter().map(|p| (*p).to_string()).collect();
    }
    if opts.write && opts.shard.is_some() {
        return Err(Error::new(
            "spec: --write with --shard would drop the other shards' rows. Write from \
             their result files instead: --write --from <file> --from <file>",
        ));
    }
    Ok(opts)
}

fn positive(text: &str) -> Result<usize, Error> {
    text.parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::new(format!("spec: {text:?} is not a positive number")))
}

/// Whether the suite path `prefix` names `file` or a directory above it.
fn covers(prefix: &str, file: &str) -> bool {
    file.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The pinned tree's `spec/` directory, fetched on first use.
fn fetch_suite() -> Result<PathBuf, Error> {
    let text = std::fs::read_to_string(root_join(LOCK))
        .map_err(|e| Error::new(format!("{LOCK}: {e}")))?;
    let field = |key: &str| {
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().to_string())
            .ok_or_else(|| Error::new(format!("{LOCK}: names no {key}")))
    };
    let checkout = crate::vendor::fetch_checkout(&Pin {
        name: "ruby".into(),
        repo: field("repo")?,
        tag: field("tag")?,
        rev: field("rev")?,
        subdir: None,
    })?;
    Ok(checkout.join("spec"))
}

/// The spec files the options name, sorted, as paths under `spec/ruby`.
fn select(suite: &Path, opts: &Options) -> Result<Vec<String>, Error> {
    let base = suite.join("ruby");
    let mut files = Vec::new();
    for path in &opts.paths {
        let at = base.join(path);
        let before = files.len();
        if at.is_file() {
            files.push(path.clone());
        } else {
            collect(&at, path, &mut files);
        }
        if files.len() == before {
            return Err(Error::new(format!("spec: ruby/spec has no {path:?}")));
        }
    }
    files.sort();
    files.dedup();
    if let Some((i, n)) = opts.shard {
        files = files.into_iter().skip(i - 1).step_by(n).collect();
    }
    Ok(files)
}

fn collect(dir: &Path, rel: &str, into: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{rel}/{name}");
        if entry.path().is_dir() {
            collect(&entry.path(), &rel, into);
        } else if name.ends_with("_spec.rb") {
            into.push(rel);
        }
    }
}

/// Run every file, `jobs` at a time, each in a process of its own.
fn run_files(
    suite: &Path,
    engine: &Path,
    files: &[String],
    opts: &Options,
) -> Result<BTreeMap<String, FileRun>, Error> {
    let scratch = Scratch::new("spec")?;
    let next = AtomicUsize::new(0);
    let done = Mutex::new(BTreeMap::new());
    let failed: Mutex<Option<Error>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..opts.jobs {
            scope.spawn(|| {
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let home = scratch.path().join(file.replace('/', "-"));
                    match run_one(suite, engine, file, &home, opts.timeout) {
                        Ok(run) => {
                            let mut done = done.lock().expect("no worker panics holding this");
                            done.insert(file.clone(), run);
                            if done.len().is_multiple_of(100) {
                                eprintln!("spec: {} of {} files", done.len(), files.len());
                            }
                        }
                        Err(e) => {
                            next.store(files.len(), Ordering::Relaxed);
                            *failed.lock().expect("no worker panics holding this") = Some(e);
                        }
                    }
                    make_removable(&home);
                    let _ = std::fs::remove_dir_all(&home);
                }
            });
        }
    });
    match failed.into_inner().expect("the workers are joined") {
        Some(e) => Err(e),
        None => Ok(done.into_inner().expect("the workers are joined")),
    }
}

/// A spec leaves directories it took the write bit off; give it back, or the
/// scratch root outlives the run.
fn make_removable(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            make_removable(&entry.path());
        }
    }
}

fn run_one(
    suite: &Path,
    engine: &Path,
    file: &str,
    home: &Path,
    timeout: Duration,
) -> Result<FileRun, Error> {
    let failed = |what: &str, e: std::io::Error| Error::new(format!("{what} for {file}: {e}"));
    std::fs::create_dir_all(home).map_err(|e| failed("creating a scratch directory", e))?;
    let report = home.join("report");
    let log = home.join("log");
    let stdio = std::fs::File::create(&log).map_err(|e| failed("creating a log", e))?;
    let stderr = stdio.try_clone().map_err(|e| failed("sharing a log", e))?;
    let base = suite.join("ruby");
    let driver = home.join("driver.rb");
    let program = DRIVER.replace("SPEC_FILE", &base.join(file).display().to_string());
    std::fs::write(&driver, program).map_err(|e| failed("writing the driver", e))?;
    let mut cmd = Command::new(engine);
    cmd.arg("-I")
        .arg(suite.join("mspec/lib"))
        .arg(driver)
        .current_dir(&base)
        .stdin(Stdio::null())
        .stdout(stdio)
        .stderr(stderr);
    // The suite reads the environment, so what a developer's shell sets
    // about gems and rubies must not reach it.
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if ["GEM", "BUNDLE", "RUBY", "LC_"].iter().any(|p| name.starts_with(p)) {
            cmd.env_remove(&key);
        }
    }
    cmd.env("XTASK_SPEC_REPORT", &report)
        .env("ZEO_CACHE", "0")
        .env("MSPEC_RUNNER", "1")
        .env("RUBY_EXE", engine)
        .env("LANG", "C.UTF-8")
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("SPEC_TEMP_DIR", home.join("tmp"));
    // A group of its own, so what a spec spawned dies with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| failed("starting the engine", e))?;
    let ended = watch(&mut child, timeout);
    #[cfg(unix)]
    // SAFETY: `kill` takes two integers. The group is the child's own, made
    // by `process_group(0)` above.
    unsafe {
        libc::kill(-(child.id().cast_signed()), libc::SIGKILL);
    }
    let _ = child.wait();
    let events = std::fs::read(&report).unwrap_or_default();
    Ok(read_events(
        &String::from_utf8_lossy(&events),
        &ended,
        || last_words(&log),
    ))
}

/// Wait for the child, or kill it at a bound. Answers how it ended.
fn watch(child: &mut std::process::Child, timeout: Duration) -> String {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.to_string(),
            Err(e) => return format!("could not be waited for: {e}"),
            Ok(None) => {}
        }
        let over = if started.elapsed() > timeout {
            Some(format!("ran longer than {}s", timeout.as_secs()))
        } else if resident(child.id()).is_some_and(|rss| rss > MAX_RSS) {
            Some(format!("allocated more than {} MiB", MAX_RSS >> 20))
        } else {
            None
        };
        if let Some(why) = over {
            let _ = child.kill();
            return why;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The child's resident memory, where the platform says it in a file.
fn resident(pid: u32) -> Option<u64> {
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

/// The last thing a dead process said, on one line.
fn last_words(log: &Path) -> String {
    let bytes = std::fs::read(log).unwrap_or_default();
    let tail = &bytes[bytes.len().saturating_sub(600)..];
    String::from_utf8_lossy(tail)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Read one report (see `spec_driver.rb` for the lines). `ended` is how the
/// process ended and `log` its own output, both for a file with no `D`.
fn read_events(report: &str, ended: &str, log: impl FnOnce() -> String) -> FileRun {
    let mut run = FileRun::default();
    let mut current: Option<String> = None;
    let mut current_failed = false;
    let mut finished = false;
    for line in report.lines() {
        let Some((kind, rest)) = line.split_at_checked(1) else {
            continue;
        };
        let rest = rest.trim();
        match kind {
            "B" => {
                run.examples += 1;
                current = Some(stable(rest));
                current_failed = false;
            }
            "F" => {
                let (name, why) = rest.split_once('\t').unwrap_or((rest, ""));
                let name = stable(name);
                // A raise in a `before` or `after` hook prefixes the
                // example's name with where it happened. It is the example's
                // failure all the same, and only its first counts.
                match &current {
                    Some(example) if name.ends_with(example.as_str()) => {
                        if !current_failed {
                            run.failures.push(Failure {
                                name: example.clone(),
                                why: why.to_string(),
                            });
                        }
                        current_failed = true;
                    }
                    _ => run.failures.push(Failure {
                        name,
                        why: why.to_string(),
                    }),
                }
            }
            "L" => run.unfinished = Some(format!("does not load: {rest}")),
            "D" => finished = true,
            _ => {}
        }
    }
    if !finished {
        let place = match &current {
            Some(example) => format!("in {example:?}"),
            None => "before its first example".to_string(),
        };
        run.unfinished = Some(format!("{ended}, {place}: {}", log()));
    }
    run
}

/// A description without what changes from run to run: an address.
fn stable(name: &str) -> String {
    static ADDRESS: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new("0x[0-9a-f]{6,}").expect("a valid pattern"));
    ADDRESS.replace_all(name, "0x…").trim().to_string()
}

fn summarize(run: &BTreeMap<String, FileRun>) {
    let mut dirs: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    for (file, r) in run {
        let row = dirs.entry(list_of(file)).or_default();
        row[0] += r.examples;
        row[1] += if r.unfinished.is_some() {
            r.examples
        } else {
            r.failures.len().min(r.examples)
        };
        row[2] += usize::from(r.unfinished.is_some());
    }
    println!("{:<34} {:>8} {:>8} {:>7}  unfinished files", "", "examples", "failing", "passing");
    let mut total = [0usize; 3];
    let row = |name: &str, [n, bad, dead]: [usize; 3]| {
        let share = 100.0 * (n - bad) as f64 / n.max(1) as f64;
        println!("{name:<34} {n:>8} {bad:>8} {share:>6.1}%  {dead}");
    };
    for (dir, counts) in &dirs {
        row(dir, *counts);
        for (sum, n) in total.iter_mut().zip(counts) {
            *sum += n;
        }
    }
    if dirs.len() > 1 {
        row("total", total);
    }
}

fn report_every_failure(run: &BTreeMap<String, FileRun>) {
    for (file, r) in run {
        if let Some(why) = &r.unfinished {
            println!("{file}: {why}");
        }
        for f in &r.failures {
            println!("{file}: {}\n    {}", f.name, f.why);
        }
    }
}

// --- the lists -------------------------------------------------------------

/// What a list says about one spec file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Known {
    /// Example name to how many rows it has: `(failing, unstable)`.
    rows: BTreeMap<String, (usize, usize)>,
    unfinished: Unfinished,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Unfinished {
    #[default]
    Never,
    Sometimes,
    Always,
}

/// The list a spec file's rows are in: `core/array/first_spec.rb` is in
/// `core/array`, and `language/regexp/x_spec.rb` in `language`.
fn list_of(file: &str) -> String {
    let mut parts = file.split('/');
    let top = parts.next().unwrap_or_default();
    match (parts.next(), parts.next()) {
        (Some(second), Some(_)) if top != "language" => format!("{top}/{second}"),
        _ => top.to_string(),
    }
}

fn list_path(list: &str) -> PathBuf {
    root_join(LISTS).join(format!("{list}.txt"))
}

/// A spec file's name inside its list.
fn name_in<'a>(list: &str, file: &'a str) -> &'a str {
    file.strip_prefix(list).map_or(file, |f| f.trim_start_matches('/'))
}

fn read_list(list: &str) -> Result<BTreeMap<String, Known>, Error> {
    match std::fs::read_to_string(list_path(list)) {
        Ok(text) => parse_list(list, &text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(Error::new(format!("{}: {e}", list_path(list).display()))),
    }
}

fn parse_list(list: &str, text: &str) -> Result<BTreeMap<String, Known>, Error> {
    let mut out: BTreeMap<String, Known> = BTreeMap::new();
    let mut file: Option<String> = None;
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(row) = line.strip_prefix("  ") else {
            let name = format!("{list}/{}", line.trim_end());
            out.entry(name.clone()).or_default();
            file = Some(name);
            continue;
        };
        let known = file
            .as_ref()
            .and_then(|f| out.get_mut(f))
            .ok_or_else(|| Error::new(format!("{list}.txt:{}: a row under no file", i + 1)))?;
        let row = row.trim_end();
        if row == format!("! {UNFINISHED}") {
            known.unfinished = Unfinished::Always;
        } else if row == format!("~! {UNFINISHED}") {
            known.unfinished = Unfinished::Sometimes;
        } else if let Some(name) = row.strip_prefix("~ ") {
            known.rows.entry(name.to_string()).or_default().1 += 1;
        } else {
            known.rows.entry(row.to_string()).or_default().0 += 1;
        }
    }
    Ok(out)
}

fn render_list(list: &str, files: &BTreeMap<String, Known>) -> String {
    let mut out = format!(
        "# The examples of ruby/spec's {list} that zeo does not pass.\n\
         # `cargo xtask spec --write {list}` writes this file.\n"
    );
    for (file, known) in files {
        if *known == Known::default() {
            continue;
        }
        let _ = writeln!(out, "{}", name_in(list, file));
        match known.unfinished {
            Unfinished::Never => {}
            Unfinished::Sometimes => {
                let _ = writeln!(out, "  ~! {UNFINISHED}");
            }
            Unfinished::Always => {
                let _ = writeln!(out, "  ! {UNFINISHED}");
            }
        }
        for (name, (failing, unstable)) in &known.rows {
            for _ in 0..*failing {
                let _ = writeln!(out, "  {name}");
            }
            for _ in 0..*unstable {
                let _ = writeln!(out, "  ~ {name}");
            }
        }
    }
    out
}

fn counts(run: &FileRun) -> BTreeMap<&str, usize> {
    let mut out = BTreeMap::new();
    for f in &run.failures {
        *out.entry(f.name.as_str()).or_default() += 1;
    }
    out
}

/// What the runs of one file say its rows are. An example that failed in
/// every run is failing, and one that failed in some is unstable; a row that
/// was already unstable stays so, since one run cannot show it settled.
fn learn(runs: &[&FileRun], old: &Known) -> Known {
    let dead = runs.iter().filter(|r| r.unfinished.is_some()).count();
    if dead == runs.len() && old.unfinished != Unfinished::Sometimes {
        return Known {
            unfinished: Unfinished::Always,
            ..Known::default()
        };
    }
    let mut known = Known::default();
    if dead > 0 || old.unfinished == Unfinished::Sometimes {
        known.unfinished = Unfinished::Sometimes;
    }
    let seen: Vec<_> = runs
        .iter()
        .filter(|r| r.unfinished.is_none())
        .map(|r| counts(r))
        .collect();
    if seen.is_empty() {
        known.rows.clone_from(&old.rows);
        return known;
    }
    let names: std::collections::BTreeSet<&str> = seen
        .iter()
        .flat_map(|c| c.keys().copied())
        .chain(old.rows.iter().filter(|(_, n)| n.1 > 0).map(|(k, _)| k.as_str()))
        .collect();
    for name in names {
        let of = |c: &BTreeMap<&str, usize>| c.get(name).copied().unwrap_or(0);
        let most = seen.iter().map(of).max().unwrap_or(0);
        let least = seen.iter().map(of).min().unwrap_or(0);
        let was = old.rows.get(name).map_or(0, |n| n.1);
        let unstable = (most - least).max(was);
        known
            .rows
            .insert(name.to_string(), (most.saturating_sub(unstable), unstable));
    }
    known
}

/// One difference a run printed.
#[derive(Debug, PartialEq, Eq)]
struct Finding {
    file: String,
    name: String,
    fixed: bool,
}

const NEW: &str = "NEW FAILURE ";
const FIXED: &str = "FIXED ";
/// A failure in a file that never reached its end before. No regression: the
/// list could not have named it.
const UNCOVERED: &str = "UNCOVERED ";

/// The findings in a CI job's log, whose lines each start with a timestamp.
fn read_log(text: &str) -> Vec<Finding> {
    text.lines()
        .filter_map(|line| {
            // `gh run view --log` puts the job and the step in front.
            let line = line.rsplit('\t').next().unwrap_or(line);
            let line = match line.split_once("Z ") {
                Some((stamp, rest)) if !stamp.contains(' ') => rest,
                _ => line,
            };
            let (fixed, rest) = match line
                .strip_prefix(NEW)
                .or_else(|| line.strip_prefix(UNCOVERED))
            {
                Some(rest) => (false, rest),
                None => (true, line.strip_prefix(FIXED)?),
            };
            let (file, name) = rest.split_once("_spec.rb: ")?;
            Some(Finding {
                file: format!("{file}_spec.rb"),
                name: name.trim_end().to_string(),
                fixed,
            })
        })
        .collect()
}

/// Edit the lists by what a log says changed.
fn apply(findings: Vec<Finding>) -> Result<(), Error> {
    let mut lists: BTreeMap<String, BTreeMap<String, Known>> = BTreeMap::new();
    for f in findings {
        let list = list_of(&f.file);
        if !lists.contains_key(&list) {
            lists.insert(list.clone(), read_list(&list)?);
        }
        let files = lists.get_mut(&list).expect("inserted above");
        edit(files.entry(f.file.clone()).or_default(), &f);
    }
    for (list, known) in &lists {
        write_list(list, known)?;
    }
    println!("spec: recorded in {LISTS}/. Read the diff: an added row is a regression.");
    Ok(())
}

fn edit(known: &mut Known, f: &Finding) {
    match (f.fixed, f.name.trim_start_matches("! ") == UNFINISHED) {
        (false, true) => {
            *known = Known {
                unfinished: Unfinished::Always,
                ..Known::default()
            };
        }
        (true, true) => known.unfinished = Unfinished::Never,
        (false, false) => known.rows.entry(f.name.clone()).or_default().0 += 1,
        (true, false) => {
            if let Some(n) = known.rows.get_mut(&f.name) {
                n.0 = n.0.saturating_sub(1);
                if *n == (0, 0) {
                    known.rows.remove(&f.name);
                }
            }
        }
    }
}

fn write_list(list: &str, known: &BTreeMap<String, Known>) -> Result<(), Error> {
    let path = list_path(list);
    if known.values().all(|k| *k == Known::default()) {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| Error::new(format!("creating {}: {e}", dir.display())))?;
    }
    crate::write_if_changed(&path, render_list(list, known).as_bytes())
}

fn record(runs: &[BTreeMap<String, FileRun>]) -> Result<(), Error> {
    let mut by_list: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for file in runs[0].keys() {
        by_list.entry(list_of(file)).or_default().push(file);
    }
    for (list, files) in by_list {
        let mut known = read_list(&list)?;
        for file in files {
            let seen: Vec<&FileRun> = runs.iter().filter_map(|r| r.get(file)).collect();
            let old = known.remove(file).unwrap_or_default();
            known.insert(file.clone(), learn(&seen, &old));
        }
        write_list(&list, &known)?;
    }
    println!("spec: recorded in {LISTS}/. Read the diff: an added row is a regression.");
    Ok(())
}

/// How one run differs from the list.
#[derive(Debug, Default, PartialEq, Eq)]
struct Verdict {
    /// Failures the list does not name.
    new: Vec<Failure>,
    /// Failures in a file the list says does not finish.
    uncovered: Vec<Failure>,
    /// Rows the run contradicts.
    stale: Vec<String>,
}

fn judge(run: &FileRun, known: &Known) -> Verdict {
    let mut out = Verdict::default();
    if let Some(why) = &run.unfinished {
        if known.unfinished == Unfinished::Never {
            out.new.push(Failure {
                name: UNFINISHED.to_string(),
                why: why.clone(),
            });
        }
        return out;
    }
    if known.unfinished == Unfinished::Always {
        out.stale.push(format!("! {UNFINISHED}"));
    }
    let seen = counts(run);
    for (name, n) in &seen {
        let (failing, unstable) = known.rows.get(*name).copied().unwrap_or_default();
        let named = run.failures.iter().filter(|f| f.name == *name);
        out.new.extend(
            named
                .skip(failing + unstable)
                .take(n.saturating_sub(failing + unstable))
                .cloned(),
        );
    }
    if known.unfinished == Unfinished::Always {
        out.uncovered = std::mem::take(&mut out.new);
    }
    for (name, (failing, _)) in &known.rows {
        let n = seen.get(name.as_str()).copied().unwrap_or(0);
        for _ in n..*failing {
            out.stale.push(name.clone());
        }
    }
    out
}

fn compare(runs: &[BTreeMap<String, FileRun>], opts: &Options) -> Result<(), Error> {
    let mut lists: BTreeMap<String, BTreeMap<String, Known>> = BTreeMap::new();
    let (mut new, mut stale) = (0usize, 0usize);
    let mut stale_lists = std::collections::BTreeSet::new();
    for (file, r) in runs.iter().flatten() {
        let list = list_of(file);
        if !lists.contains_key(&list) {
            lists.insert(list.clone(), read_list(&list)?);
        }
        let known = lists[&list].get(file).cloned().unwrap_or_default();
        let verdict = judge(r, &known);
        let new_rows = verdict.new.iter().map(|f| (NEW, f));
        for (label, f) in new_rows.chain(verdict.uncovered.iter().map(|f| (UNCOVERED, f))) {
            let why: String = if opts.verbose {
                f.why.clone()
            } else {
                f.why.chars().take(200).collect()
            };
            println!("{label}{file}: {}\n    {why}", f.name);
        }
        for name in &verdict.stale {
            println!("{FIXED}{file}: {name}");
            stale_lists.insert(list.clone());
        }
        new += verdict.new.len();
        stale += verdict.stale.len();
    }
    if stale > 0 {
        let names: Vec<String> = stale_lists.into_iter().collect();
        println!(
            "\nspec: {stale} known failure(s) no longer fail. Take them off the list, so \
             that they cannot come back unseen:\n    cargo xtask spec --write {}",
            names.join(" ")
        );
    }
    if new == 0 {
        println!("\nspec: no regressions");
        return Ok(());
    }
    println!("\nspec: {new} failure(s) that {LISTS}/ does not name. They passed before.");
    Err(Error::reported())
}

// --- result files ----------------------------------------------------------

fn write_results(path: &Path, run: &BTreeMap<String, FileRun>) -> Result<(), Error> {
    let files: serde_json::Map<String, serde_json::Value> = run
        .iter()
        .map(|(file, r)| {
            let failures: Vec<_> = r.failures.iter().map(|f| [&f.name, &f.why]).collect();
            (
                file.clone(),
                serde_json::json!({
                    "examples": r.examples,
                    "failures": failures,
                    "unfinished": r.unfinished,
                }),
            )
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&files).expect("strings and numbers serialize");
    text.push('\n');
    let path = root().join(path);
    std::fs::write(&path, text).map_err(|e| Error::new(format!("writing {}: {e}", path.display())))
}

fn read_results(path: &Path, text: &str) -> Result<BTreeMap<String, FileRun>, Error> {
    let bad = |e: &dyn std::fmt::Display| Error::new(format!("{}: {e}", path.display()));
    let files: BTreeMap<String, serde_json::Value> =
        serde_json::from_str(text).map_err(|e| bad(&e))?;
    files
        .into_iter()
        .map(|(file, v)| {
            let failures = v["failures"].as_array().map_or(&[][..], Vec::as_slice);
            let run = FileRun {
                examples: v["examples"].as_u64().ok_or_else(|| bad(&"no example count"))? as usize,
                failures: failures
                    .iter()
                    .map(|f| Failure {
                        name: f[0].as_str().unwrap_or_default().to_string(),
                        why: f[1].as_str().unwrap_or_default().to_string(),
                    })
                    .collect(),
                unfinished: v["unfinished"].as_str().map(str::to_string),
            };
            Ok((file, run))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failing(names: &[&str]) -> FileRun {
        FileRun {
            examples: 9,
            failures: names
                .iter()
                .map(|n| Failure {
                    name: (*n).to_string(),
                    why: "why".to_string(),
                })
                .collect(),
            unfinished: None,
        }
    }

    fn dead() -> FileRun {
        FileRun {
            unfinished: Some("signal: 6".into()),
            ..FileRun::default()
        }
    }

    #[test]
    fn a_report_that_reached_its_end_is_its_failures() {
        let run = read_events(
            "B A#b one\nF A#b one\tExpected 1\nB A#b two\nD\n",
            "exit status: 0",
            String::new,
        );
        assert_eq!(run.examples, 2);
        assert_eq!(run.failures.len(), 1);
        assert_eq!(run.failures[0].name, "A#b one");
        assert_eq!(run.failures[0].why, "Expected 1");
        assert_eq!(run.unfinished, None);
    }

    #[test]
    fn a_hook_that_raises_is_its_examples_one_failure() {
        let run = read_events(
            "B A#b one\nF An exception occurred during: before :each A#b one\tx\nF A#b one\ty\nD\n",
            "",
            String::new,
        );
        assert_eq!(run.failures.len(), 1);
        assert_eq!(run.failures[0].name, "A#b one");
    }

    #[test]
    fn a_report_that_stops_names_the_example_it_died_in() {
        let run = read_events("B A#b one\nB A#b two\n", "signal: 6", || "boom".into());
        let why = run.unfinished.expect("no D line");
        assert!(why.contains("signal: 6") && why.contains("A#b two") && why.contains("boom"));
    }

    #[test]
    fn a_list_reads_back_as_it_was_written() {
        let mut files = BTreeMap::new();
        files.insert("core/array/a_spec.rb".to_string(), learn(&[&dead()], &Known::default()));
        files.insert(
            "core/array/b_spec.rb".to_string(),
            learn(&[&failing(&["x", "x", "y"]), &failing(&["x"])], &Known::default()),
        );
        let text = render_list("core/array", &files);
        assert!(text.contains("a_spec.rb\n  ! does not finish\n"), "{text}");
        assert!(text.contains("b_spec.rb\n  x\n  ~ x\n  ~ y\n"), "{text}");
        assert_eq!(parse_list("core/array", &text).ok(), Some(files));
    }

    #[test]
    fn a_new_failure_and_a_fixed_one_are_both_findings() {
        let known = learn(&[&failing(&["old", "gone"])], &Known::default());
        let verdict = judge(&failing(&["old", "new"]), &known);
        assert_eq!(verdict.new.len(), 1);
        assert_eq!(verdict.new[0].name, "new");
        assert_eq!(verdict.stale, ["gone"]);
        assert_eq!(judge(&failing(&["old", "gone"]), &known), Verdict::default());
    }

    #[test]
    fn a_repeated_description_is_counted_not_merged() {
        let known = learn(&[&failing(&["x", "x"])], &Known::default());
        assert_eq!(judge(&failing(&["x"]), &known).stale, ["x"]);
        assert_eq!(judge(&failing(&["x", "x", "x"]), &known).new.len(), 1);
    }

    #[test]
    fn an_unstable_row_may_pass_or_fail() {
        let known = learn(&[&failing(&["x"]), &failing(&[])], &Known::default());
        assert_eq!(judge(&failing(&["x"]), &known), Verdict::default());
        assert_eq!(judge(&failing(&[]), &known), Verdict::default());
        // One settled run does not settle it.
        assert_eq!(learn(&[&failing(&["x"])], &known), known);
    }

    #[test]
    fn a_file_that_stops_finishing_is_new_and_one_that_starts_is_fixed() {
        let known = learn(&[&dead()], &Known::default());
        assert_eq!(judge(&dead(), &known), Verdict::default());
        assert_eq!(judge(&failing(&[]), &known).stale.len(), 1);
        // What it fails once it finishes is not a regression.
        let finished = judge(&failing(&["x"]), &known);
        assert_eq!((finished.new.len(), finished.uncovered.len()), (0, 1));
        assert_eq!(judge(&dead(), &Known::default()).new.len(), 1);
    }

    #[test]
    fn a_ci_log_edits_the_list_it_was_checked_against() {
        let log = "2026-12-30T08:00:02.2Z NEW FAILURE core/a/b_spec.rb: A#b: one \n\
                   2026-12-30T08:00:02.2Z     NoMethodError: x\n\
                   spec 1/4\tRun it\t2026-12-30T08:00:02.2Z FIXED core/a/b_spec.rb: two\n\
                   UNCOVERED core/a/b_spec.rb: three\n\
                   FIXED core/a/b_spec.rb: ! does not finish\n";
        let findings = read_log(log);
        assert_eq!(findings.len(), 4);
        assert_eq!(findings[0].name, "A#b: one");
        let mut known = learn(&[&failing(&["two", "two"])], &Known::default());
        known.unfinished = Unfinished::Always;
        findings.iter().for_each(|f| edit(&mut known, f));
        assert_eq!(
            known,
            learn(&[&failing(&["A#b: one", "three", "two"])], &Known::default())
        );
    }

    #[test]
    fn a_file_belongs_to_its_directorys_list() {
        assert_eq!(list_of("core/array/first_spec.rb"), "core/array");
        assert_eq!(list_of("core/array/pack/a_spec.rb"), "core/array");
        assert_eq!(list_of("language/regexp/anchors_spec.rb"), "language");
        assert_eq!(list_of("language/alias_spec.rb"), "language");
        assert_eq!(name_in("core/array", "core/array/pack/a_spec.rb"), "pack/a_spec.rb");
    }
}
