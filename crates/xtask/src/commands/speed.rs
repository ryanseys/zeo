//! `cargo xtask speed` -- how many instructions compiled programs execute,
//! held to recorded counts.
//!
//! Instructions rather than seconds, because a shared CI machine is too noisy
//! to time on: two runs of one binary differ by a few in a million here and
//! by tens of percent on a clock. It is a proxy. It does not see a cache miss
//! or a stalled atomic, so a claim that something is FASTER still needs
//! `cargo bench`. What it does see is a call that stopped being cached.
//!
//! Two kinds of row, both in `test/speed/instructions.txt`:
//!
//! - A program under `test/speed/` is one loop over one operation. It runs
//!   twice, with two iteration counts, and the row is the difference per
//!   iteration, so start-up is not in it. An operation that falls off its
//!   inline cache costs several times its row.
//! - A program from the benchmark bank is counted whole.
//!
//! A count may exceed its row by [`TOLERANCE`]. Past that the run fails. A gain
//! is reported and does not fail, and should be recorded: an unrecorded gain
//! is one the next change can lose without anyone seeing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::tempdir::Scratch;
use crate::{Error, root_join};

const USAGE: &str = "\
usage: cargo xtask speed [<name>...] [options]

Counts the instructions each program executes under valgrind, and compares
with test/speed/instructions.txt. A name is a program under test/speed/ or
one of the benchmarks the list names. The default is all of them.

  --write       record this run's counts
  --jobs <n>    programs at once. Default: one per CPU

ZEO_BIN names the zeo to measure; without it, a release build is made first.
The counts are x86_64 Linux's, and `valgrind` must be on PATH.
";

const LIST: &str = "test/speed/instructions.txt";
/// How far a count may move before it is a finding.
const TOLERANCE: f64 = 0.05;
/// The two iteration counts a loop runs with. The first is past anything
/// that happens once (a site filling, a buffer's first growth).
const FEW: u64 = 1_000;
const MANY: u64 = 21_000;
/// Seconds one program may run under valgrind. The longest takes about 40.
const LIMIT: &str = "240";
/// The benchmarks counted whole: each finishes in tens of milliseconds
/// natively, and between them they cover floats, integers, strings, hashes,
/// closures, allocation and method calls.
const BENCHES: &[&str] = &[
    "bm_binary_trees",
    "bm_fannkuch",
    "bm_huffman",
    "bm_jekyll_lite",
    "bm_micro_lisp",
    "bm_nbody",
    "bm_poly_cells",
    "bm_sinatra_mini",
    "bm_sort_by",
    "bm_spectral_norm",
    "bm_wordfreq",
];

#[derive(Clone)]
struct Program {
    name: String,
    source: PathBuf,
    is_loop: bool,
}

pub fn run(args: &[String]) -> Result<(), Error> {
    let mut write = false;
    let mut jobs = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let mut names = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(());
            }
            "--write" => write = true,
            "--jobs" => {
                jobs = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| Error::new(format!("speed: --jobs needs a number\n\n{USAGE}")))?;
            }
            flag if flag.starts_with('-') => {
                return Err(Error::new(format!(
                    "speed: unknown option {flag:?}\n\n{USAGE}"
                )));
            }
            name => names.push(name.to_string()),
        }
    }
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err(Error::new(
            "speed: the recorded counts are x86_64 Linux's. `cargo xtask linux` is the \
             container for it",
        ));
    }
    let programs = select(&names)?;
    let zeo = crate::build_zeo()?;
    let zeo = std::fs::canonicalize(&zeo)
        .map_err(|e| Error::new(format!("speed: {}: {e}", zeo.display())))?;
    let counts = measure(&zeo, &programs, jobs)?;
    let mut list = read_list()?;
    if write {
        list.extend(counts);
        // A program that left the tree leaves the list with it.
        let all: Vec<String> = every_program()?.into_iter().map(|p| p.name).collect();
        list.retain(|name, _| all.contains(name));
        crate::write_if_changed(&root_join(LIST), render(&list).as_bytes())?;
        println!("speed: recorded in {LIST}");
        return Ok(());
    }
    compare(&counts, &list)
}

fn every_program() -> Result<Vec<Program>, Error> {
    let dir = root_join("test/speed");
    let entries =
        std::fs::read_dir(&dir).map_err(|e| Error::new(format!("{}: {e}", dir.display())))?;
    let mut out: Vec<Program> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rb"))
        .map(|source| Program {
            name: source
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            source,
            is_loop: true,
        })
        .collect();
    out.extend(BENCHES.iter().map(|name| Program {
        name: (*name).to_string(),
        source: root_join(format!("test/bench/{name}.rb")),
        is_loop: false,
    }));
    out.sort_by(|a, b| (!a.is_loop, &a.name).cmp(&(!b.is_loop, &b.name)));
    Ok(out)
}

fn select(names: &[String]) -> Result<Vec<Program>, Error> {
    let all = every_program()?;
    if names.is_empty() {
        return Ok(all);
    }
    names
        .iter()
        .map(|name| {
            all.iter()
                .find(|p| p.name == *name)
                .cloned()
                .ok_or_else(|| Error::new(format!("speed: no program is called {name:?}")))
        })
        .collect()
}

fn measure(
    zeo: &Path,
    programs: &[Program],
    jobs: usize,
) -> Result<BTreeMap<String, f64>, Error> {
    let scratch = Scratch::new("speed")?;
    let next = AtomicUsize::new(0);
    let done: Mutex<Result<BTreeMap<String, f64>, Error>> = Mutex::new(Ok(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                while let Some(program) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let started = std::time::Instant::now();
                    let count = count_program(zeo, program, scratch.path());
                    eprintln!("speed: {} took {:.1?}", program.name, started.elapsed());
                    let mut done = done.lock().expect("no worker panics holding this");
                    match (&mut *done, count) {
                        (Ok(counts), Ok(n)) => {
                            counts.insert(program.name.clone(), n);
                        }
                        (Ok(_), Err(e)) => *done = Err(e),
                        (Err(_), _) => return,
                    }
                }
            });
        }
    });
    done.into_inner().expect("the workers are joined")
}

fn count_program(zeo: &Path, program: &Program, scratch: &Path) -> Result<f64, Error> {
    let binary = scratch.join(&program.name);
    let out = crate::exec::run_command(
        Command::new(zeo)
            .arg("-o")
            .arg(&binary)
            .arg(&program.source)
            .current_dir(scratch),
        crate::exec::Capture::Both,
        None,
    )?;
    if !out.success() {
        return Err(Error::new(format!(
            "speed: {} does not compile:\n{}",
            program.name,
            out.stderr_text()
        )));
    }
    if program.is_loop {
        let few = instructions(&binary, &program.name, Some(FEW), scratch)?;
        let many = instructions(&binary, &program.name, Some(MANY), scratch)?;
        Ok((many - few) / (MANY - FEW) as f64)
    } else {
        instructions(&binary, &program.name, None, scratch)
    }
}

fn instructions(
    binary: &Path,
    name: &str,
    iterations: Option<u64>,
    scratch: &Path,
) -> Result<f64, Error> {
    let log = scratch.join(format!("{name}.{}.log", iterations.unwrap_or(0)));
    // Bounded: a program that hangs is a finding, not a job that times out
    // without saying which one it was.
    let mut cmd = Command::new("timeout");
    cmd.args(["--kill-after=5", LIMIT, "valgrind"])
        .arg("--tool=cachegrind")
        // valgrind runs one thread at a time, and without this a thread that
        // spins can keep the lock from the one it is waiting for.
        .arg("--fair-sched=try")
        .arg("--cache-sim=no")
        .arg("--cachegrind-out-file=/dev/null")
        .arg(format!("--log-file={}", log.display()))
        .arg(binary)
        .current_dir(scratch)
        .stdin(Stdio::null())
        // The environment is copied onto the stack, so its size is in the
        // count. The same one for everybody.
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", scratch)
        .env("LANG", "C.UTF-8");
    if let Some(n) = iterations {
        cmd.arg(n.to_string());
    }
    let out = crate::exec::run_command(&mut cmd, crate::exec::Capture::Both, None)?;
    let report = std::fs::read_to_string(&log).unwrap_or_default();
    if out.code == Some(124) {
        return Err(Error::new(format!(
            "speed: {name} ran longer than {LIMIT}s under valgrind"
        )));
    }
    if !out.success() {
        return Err(Error::new(format!(
            "speed: {name} failed under valgrind ({}):\n{}{report}",
            out.code_text(),
            out.stderr_text()
        )));
    }
    read_count(&report)
        .ok_or_else(|| Error::new(format!("speed: valgrind counted nothing:\n{report}")))
}

/// The count off cachegrind's `I refs: 1,234` line.
fn read_count(report: &str) -> Option<f64> {
    let line = report.lines().find(|l| l.contains("I ") && l.contains("refs:"))?;
    let digits: String = line
        .rsplit(':')
        .next()?
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn read_list() -> Result<BTreeMap<String, f64>, Error> {
    let text = match std::fs::read_to_string(root_join(LIST)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(Error::new(format!("{LIST}: {e}"))),
    };
    parse_list(&text)
}

fn parse_list(text: &str) -> Result<BTreeMap<String, f64>, Error> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next().map(str::parse)) {
                (Some(name), Some(Ok(n))) => Ok((name.to_string(), n)),
                _ => Err(Error::new(format!("{LIST}: {line:?} is not `<name> <count>`"))),
            }
        })
        .collect()
}

fn render(list: &BTreeMap<String, f64>) -> String {
    let mut out = String::from(
        "# Instructions executed on x86_64 Linux. `cargo xtask speed --write` writes this\n\
         # file. A `bm_` row is a whole benchmark; every other row is one iteration of\n\
         # the loop in the program of that name beside this file.\n",
    );
    let (benches, loops): (Vec<_>, Vec<_>) =
        list.iter().partition(|(name, _)| name.starts_with("bm_"));
    for (name, n) in loops {
        out.push_str(&format!("{name:<18} {n:>12.1}\n"));
    }
    for (name, n) in benches {
        out.push_str(&format!("{name:<18} {n:>12.0}\n"));
    }
    out
}

fn compare(counts: &BTreeMap<String, f64>, list: &BTreeMap<String, f64>) -> Result<(), Error> {
    let (mut slower, mut faster, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    println!("{:<18} {:>14} {:>14}", "", "recorded", "now");
    for (name, now) in counts {
        let Some(was) = list.get(name) else {
            println!("{name:<18} {:>14} {now:>14.1}", "-");
            unknown.push(name.as_str());
            continue;
        };
        let change = now / was - 1.0;
        println!("{name:<18} {was:>14.1} {now:>14.1}  {:>+6.1}%", change * 100.0);
        if change > TOLERANCE {
            slower.push(name.as_str());
        } else if change < -TOLERANCE {
            faster.push(name.as_str());
        }
    }
    if slower.is_empty() && faster.is_empty() && unknown.is_empty() {
        println!("speed: every count is within {:.0}%", TOLERANCE * 100.0);
        return Ok(());
    }
    if !slower.is_empty() {
        println!(
            "\nspeed: {} executes more instructions than recorded. If the change is worth \
             it, record it and say why in the pull request:\n    cargo xtask speed --write {}",
            slower.join(", "),
            slower.join(" ")
        );
    }
    if !faster.is_empty() {
        println!(
            "\nspeed: {} executes fewer. Record it, so it cannot be lost again:\n    \
             cargo xtask speed --write {}",
            faster.join(", "),
            faster.join(" ")
        );
        if slower.is_empty() && unknown.is_empty() {
            return Ok(());
        }
    }
    if !unknown.is_empty() {
        println!(
            "\nspeed: {LIST} has no row for {}:\n    cargo xtask speed --write {}",
            unknown.join(", "),
            unknown.join(" ")
        );
    }
    Err(Error::reported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_is_read_off_valgrinds_report() {
        let report = "==7== Cachegrind\n==7== \n==7== I   refs:      1,234,567\n";
        assert_eq!(read_count(report), Some(1_234_567.0));
        assert_eq!(read_count("==7== nothing"), None);
    }

    #[test]
    fn a_list_reads_back_as_it_was_written() {
        let list: BTreeMap<String, f64> =
            [("array_index".to_string(), 21.5), ("bm_nbody".to_string(), 12_345.0)].into();
        assert_eq!(parse_list(&render(&list)).ok(), Some(list));
    }

    #[test]
    fn a_count_past_the_tolerance_fails_only_when_it_grew() {
        let list: BTreeMap<String, f64> = [("x".to_string(), 100.0)].into();
        let now = |n: f64| BTreeMap::from([("x".to_string(), n)]);
        assert!(compare(&now(104.0), &list).is_ok());
        assert!(compare(&now(106.0), &list).is_err());
        assert!(compare(&now(94.0), &list).is_ok());
        assert!(compare(&now(100.0), &BTreeMap::new()).is_err());
    }

    #[test]
    fn every_benchmark_named_is_in_the_bank() {
        for name in BENCHES {
            assert!(root_join(format!("test/bench/{name}.rb")).is_file(), "{name}");
        }
    }
}
