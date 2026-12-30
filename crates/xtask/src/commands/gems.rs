//! `cargo xtask gems` -- one small program per popular gem, held to ruby's
//! answer.
//!
//! `test-gem` asks whether zeo can compile a gem. This asks whether the gem
//! then does its job: each program under `test/gems/` requires one gem the
//! way its README does and prints one thing. They resolve against a lock of
//! their own, because the repo's `Gemfile.lock` is what zeo ships.
//!
//! Not a corpus suite: the gems are 40 MB nobody needs in the edit loop, and
//! most of them take half a minute to compile.
//!
//! `test/gems/failing.txt` names the programs zeo gets wrong. One that fails
//! and is not named there fails the run. One that starts passing is reported.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::case::{Answer, Case, Trailer};
use crate::exec::{self, Capture};
use crate::tempdir::Scratch;
use crate::{Error, root, root_join};

const USAGE: &str = "\
usage: cargo xtask gems [<name>...] [options]

Runs the programs under test/gems/ and compares their output with ruby's.
The first run fetches the gems test/gems/Gemfile.lock names.

  --write           record which programs fail, in test/gems/failing.txt
  --bless           record ruby's answers under each program's __END__. Builds
                    the gems for the pinned ruby first
  --jobs <n>        programs at once. Default: one per CPU
  --timeout <secs>  bound on one program. Default: 300

ZEO_BIN names the zeo to run; without it, a release build is made first.
";

const PROGRAMS: &str = "test/gems";
const FAILING: &str = "test/gems/failing.txt";
const STORE: &str = "vendor/gems-smoke";
const ORACLE_STORE: &str = "vendor/bundle-smoke";

pub fn run(args: &[String]) -> Result<(), Error> {
    let (mut write, mut bless) = (false, false);
    let mut jobs = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let mut timeout = Duration::from_secs(300);
    let mut names: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut number = || {
            it.next()
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| Error::new(format!("gems: {arg} needs a number\n\n{USAGE}")))
        };
        match arg.as_str() {
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(());
            }
            "--write" => write = true,
            "--bless" => bless = true,
            "--jobs" => jobs = number()?,
            "--timeout" => timeout = Duration::from_secs(number()? as u64),
            flag if flag.starts_with('-') => {
                return Err(Error::new(format!(
                    "gems: unknown option {flag:?}\n\n{USAGE}"
                )));
            }
            name => names.push(name.to_string()),
        }
    }
    let programs = select(&names)?;
    let store = root_join(STORE);
    let cached = super::deps::fetch_store(&root_join(PROGRAMS).join("Gemfile.lock"), &store)?;
    if bless {
        let store = super::deps::install_for_oracle(&cached, &root_join(ORACLE_STORE))?;
        return programs.iter().try_for_each(|p| record_answer(p, &store));
    }
    let zeo = crate::build_zeo()?;
    let zeo = std::fs::canonicalize(&zeo)
        .map_err(|e| Error::new(format!("gems: {}: {e}", zeo.display())))?;
    let outcomes = run_all(&zeo, &store, &programs, jobs, timeout)?;
    if write {
        return record_failing(&outcomes);
    }
    compare(&outcomes)
}

fn name_of(program: &Path) -> String {
    program
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn select(names: &[String]) -> Result<Vec<PathBuf>, Error> {
    let dir = root_join(PROGRAMS);
    let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| Error::new(format!("{}: {e}", dir.display())))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rb"))
        .collect();
    all.sort();
    if names.is_empty() {
        return Ok(all);
    }
    names
        .iter()
        .map(|name| {
            all.iter()
                .find(|p| name_of(p) == *name)
                .cloned()
                .ok_or_else(|| Error::new(format!("gems: there is no {PROGRAMS}/{name}.rb")))
        })
        .collect()
}

/// Each program's name, and why it failed when it did.
type Outcomes = BTreeMap<String, Option<String>>;

fn run_all(
    zeo: &Path,
    store: &Path,
    programs: &[PathBuf],
    jobs: usize,
    timeout: Duration,
) -> Result<Outcomes, Error> {
    let scratch = Scratch::new("gems")?;
    let next = AtomicUsize::new(0);
    let done: Mutex<Result<Outcomes, Error>> = Mutex::new(Ok(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                while let Some(program) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let outcome = run_one(zeo, store, program, scratch.path(), timeout);
                    let mut done = done.lock().expect("no worker panics holding this");
                    match (&mut *done, outcome) {
                        (Ok(outcomes), Ok(why)) => {
                            let name = name_of(program);
                            match &why {
                                None => println!("ok    {name}"),
                                Some(why) => println!("fail  {name}: {why}"),
                            }
                            outcomes.insert(name, why);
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

/// Run one program under zeo. `Some` is why its answer is not ruby's.
///
/// Only stdout and the exit status are held: a gem's own warnings depend on
/// which of its files a compile reads, and are not what these ask about.
fn run_one(
    zeo: &Path,
    store: &Path,
    program: &Path,
    scratch: &Path,
    timeout: Duration,
) -> Result<Option<String>, Error> {
    let case = Case::read(program).map_err(Error::new)?;
    let Some(trailer) = &case.trailer else {
        return Err(Error::new(format!(
            "{} records no answer: cargo xtask gems --bless {}",
            program.display(),
            name_of(program)
        )));
    };
    let want = trailer.for_host();
    let home = scratch.join(name_of(program));
    std::fs::create_dir_all(&home)
        .map_err(|e| Error::new(format!("creating {}: {e}", home.display())))?;
    // `timeout` bounds the child, and takes what it spawned with it.
    let mut cmd = Command::new("timeout");
    cmd.arg("--kill-after=5")
        .arg(timeout.as_secs().to_string())
        .arg(zeo)
        .arg("-W0")
        .arg("--gem-path")
        .arg(store)
        .arg("--bundle-gemfile")
        .arg(root_join(PROGRAMS).join("Gemfile"))
        .arg(program)
        .current_dir(&home)
        .stdin(std::process::Stdio::null())
        .env("HOME", &home)
        .env("ZEO_CACHE", "0");
    for key in ["GEM_HOME", "GEM_PATH", "BUNDLE_GEMFILE", "RUBYOPT", "RUBYLIB"] {
        cmd.env_remove(key);
    }
    let out = exec::run_command(&mut cmd, Capture::Both, None)?;
    if out.code == Some(124) {
        return Ok(Some(format!("ran longer than {}s", timeout.as_secs())));
    }
    if out.exit() == want.exit && out.stdout == want.stdout {
        return Ok(None);
    }
    let said = if out.stderr.is_empty() {
        out.stdout_text()
    } else {
        out.stderr_text()
    };
    Ok(Some(format!("{}: {}", out.exit(), first_words(&said))))
}

/// The start of a complaint, on one line and without this checkout's path.
fn first_words(text: &str) -> String {
    let line = text
        .replace(&format!("{}/", root().display()), "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    line.chars().take(300).collect()
}

/// Run one program under the pinned ruby and record what it printed.
fn record_answer(program: &Path, store: &Path) -> Result<(), Error> {
    let oracle = crate::oracle::find(root()).map_err(Error::new)?;
    let case = Case::read(program).map_err(Error::new)?;
    let mut cmd = Command::new(&oracle.bin);
    cmd.args(["-W0", "-rbundler/setup"])
        .arg(program)
        .env("GEM_HOME", store)
        .env("GEM_PATH", store)
        .env("BUNDLE_GEMFILE", root_join(PROGRAMS).join("Gemfile"))
        .env("BUNDLE_FROZEN", "true")
        .env_remove("RUBYOPT")
        .env_remove("RUBYLIB");
    let out = exec::run_command(&mut cmd, Capture::Both, None)?;
    if !out.success() {
        return Err(Error::new(format!(
            "{} fails under ruby itself:\n{}",
            program.display(),
            out.stderr_text()
        )));
    }
    let trailer = Trailer {
        answer: Answer {
            exit: out.exit(),
            stdout: out.stdout,
            stderr: Vec::new(),
        },
        linux: None,
    };
    crate::write_if_changed(program, &Case::render(&case.program, &trailer))
}

/// The failing programs and the reason recorded beside each.
fn read_failing() -> Result<BTreeMap<String, String>, Error> {
    match std::fs::read_to_string(root_join(FAILING)) {
        Ok(text) => Ok(parse_failing(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(Error::new(format!("{FAILING}: {e}"))),
    }
}

fn parse_failing(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (name, why) = l.split_once(": ").unwrap_or((l.trim_end_matches(':'), ""));
            (name.to_string(), why.to_string())
        })
        .collect()
}

fn record_failing(outcomes: &Outcomes) -> Result<(), Error> {
    let mut failing = read_failing()?;
    for (name, why) in outcomes {
        match why {
            // The first reason stays: it is there to be read, and a run on
            // another machine must not rewrite every line of it.
            Some(why) => {
                failing.entry(name.clone()).or_insert_with(|| why.clone());
            }
            None => {
                failing.remove(name);
            }
        }
    }
    let mut out = String::from(
        "# The programs beside this file that zeo gets wrong, and what it said when they\n\
         # were recorded. `cargo xtask gems --write` writes this file.\n",
    );
    for (name, why) in &failing {
        out.push_str(&format!("{name}: {why}\n"));
    }
    crate::write_if_changed(&root_join(FAILING), out.as_bytes())?;
    println!("gems: {} failing, recorded in {FAILING}", failing.len());
    Ok(())
}

fn compare(outcomes: &Outcomes) -> Result<(), Error> {
    let known = read_failing()?;
    let passing = outcomes.values().filter(|w| w.is_none()).count();
    println!("gems: {passing} of {} pass", outcomes.len());
    let broken: Vec<&str> = outcomes
        .iter()
        .filter(|(name, why)| why.is_some() && !known.contains_key(*name))
        .map(|(name, _)| name.as_str())
        .collect();
    let fixed: Vec<&str> = outcomes
        .iter()
        .filter(|(name, why)| why.is_none() && known.contains_key(*name))
        .map(|(name, _)| name.as_str())
        .collect();
    if !broken.is_empty() {
        println!("\ngems: passed before, and fail now: {}", broken.join(", "));
    }
    if !fixed.is_empty() {
        println!(
            "\ngems: fixed. Take them off the list, so that they cannot come back unseen:\n    \
             cargo xtask gems --write {}",
            fixed.join(" ")
        );
    }
    if broken.is_empty() {
        return Ok(());
    }
    Err(Error::reported())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_may_hold_a_colon() {
        let failing = parse_failing("# note\npry: exit 1: a: b\n");
        assert_eq!(failing["pry"], "exit 1: a: b");
    }

    #[test]
    fn every_program_records_an_answer_and_every_listed_failure_exists() {
        let programs = select(&[]).unwrap_or_default();
        assert!(programs.len() > 40, "found {} programs", programs.len());
        for program in &programs {
            let case = Case::read(program).unwrap_or_else(|e| panic!("{e}"));
            assert!(case.trailer.is_some(), "{} has no answer", program.display());
        }
        let names: Vec<String> = programs.iter().map(|p| name_of(p)).collect();
        for name in read_failing().unwrap_or_default().keys() {
            assert!(names.contains(name), "{FAILING} lists {name}");
        }
    }
}
