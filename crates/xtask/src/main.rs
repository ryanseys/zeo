//! The repo's own chores, reachable with nothing but cargo.
//!
//! `cargo xtask <command>` -- the alias is in `.cargo/config.toml`. Every
//! command here runs against a checkout, never against an installed zeo, and
//! nothing here is shipped: this crate is `publish = false`.
//!
//! Argument parsing is hand-rolled, the same as the compiler's own CLI. The
//! flags are few and the alternative is a dependency the workspace does not
//! otherwise carry.

use std::path::{Path, PathBuf};

// The corpus file format and suite table, shared with the harness so the
// contract is written once (`crates/zeo/tests/corpus/`).
#[path = "../../zeo/tests/corpus/case.rs"]
#[allow(
    dead_code,
    reason = "shared through `#[path]`; each binary uses a part of it"
)]
mod case;
#[path = "../../zeo/tests/corpus/compare.rs"]
#[allow(
    dead_code,
    reason = "shared through `#[path]`; each binary uses a part of it"
)]
mod compare;
#[path = "../../zeo/tests/corpus/normalize.rs"]
#[allow(
    dead_code,
    reason = "shared through `#[path]`; each binary uses a part of it"
)]
mod normalize;
#[path = "../../zeo/tests/corpus/oracle.rs"]
#[allow(
    dead_code,
    reason = "shared through `#[path]`; each binary uses a part of it"
)]
mod oracle;
#[path = "../../zeo/tests/corpus/suites.rs"]
#[allow(
    dead_code,
    reason = "shared through `#[path]`; each binary uses a part of it"
)]
mod suites;

mod commands;
mod exec;
mod payload;
mod ruby;
mod tempdir;
mod vendor;

/// A chore that could not finish, with the reason a person needs.
pub struct Error {
    message: String,
    /// The command already said what went wrong, in its own words and its own
    /// place. A verdict like "4 divergent rows" is a FINDING the report has
    /// already laid out row by row; repeating it under an `xtask:` prefix
    /// would read as a second, tool-level failure.
    reported: bool,
}

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Error {
            message: message.into(),
            reported: false,
        }
    }

    /// Exit nonzero, printing nothing further.
    pub fn reported() -> Self {
        Error {
            message: String::new(),
            reported: true,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The repo root: this crate's `../..`, baked in at compile time.
pub fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/xtask sits two levels under the workspace root")
}

pub fn root_join(rel: impl AsRef<Path>) -> PathBuf {
    root().join(rel)
}

/// Build the release `zeo` unless `ZEO_BIN` names one, and answer its path.
/// Release, because that is what every ledger and golden was recorded
/// against.
pub fn build_zeo() -> Result<PathBuf, Error> {
    let bin = commands::bless::zeo_bin();
    if std::env::var_os("ZEO_BIN").is_some() {
        return Ok(bin);
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = exec::run(
        &[&cargo, "build", "--quiet", "--release", "-p", "zeo"],
        root(),
        &[],
        exec::Capture::Nothing,
    )?;
    if !out.success() {
        return Err(Error::new("cargo build -p zeo failed"));
    }
    Ok(bin)
}

/// Write only when the bytes differ, so an unchanged generated file keeps its
/// mtime and a build that keys on it does not redo itself.
pub fn write_if_changed(path: &Path, content: &[u8]) -> Result<(), Error> {
    if std::fs::read(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    std::fs::write(path, content)
        .map_err(|e| Error::new(format!("writing {}: {e}", path.display())))
}

const USAGE: &str = "\
usage: cargo xtask <command> [options]

commands:
  bless           record a program's answer under its `__END__` from the oracle
  capi-sweep      record ruby's answers for the C-gem sweep's smoke programs
  check           every non-test check CI runs, in order
  check-c-headers regenerate and check what MRI's C headers pin
  deps            fetch the libraries Gemfile.lock names (no ruby needed)
  dist            assemble the relocatable distribution
  gem             build the platform gem from a dist staging
  gems            run a small program for each of 44 popular gems
  linux           run the suites in the linux container
  promote-gap     move a gap that started matching ruby into a topic directory
  spec            run ruby/spec, held to the known failures in test/spec/
  speed           count the instructions compiled programs execute
  stage-crate     stage the artifacts the published crate ships
  test-gem        can zeo compile this gem? one row of TSV per gem
  timings         what the last test run cost, read back out of its JUnit

`cargo xtask <command> --help` describes one command.
";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first() else {
        eprint!("{USAGE}");
        return std::process::ExitCode::FAILURE;
    };
    if command == "--help" || command == "-h" {
        print!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    let rest = &args[1..];
    let result = match command.as_str() {
        "bless" => commands::bless::run(rest),
        "capi-sweep" => commands::capi_sweep::run(rest),
        "check" => commands::check::run(rest),
        "check-c-headers" => commands::check_c_headers::run(rest),
        "deps" => commands::deps::run(rest),
        "dist" => commands::dist::run(rest),
        "gem" => commands::gem::run(rest),
        "gems" => commands::gems::run(rest),
        "linux" => commands::linux::run(rest),
        "promote-gap" => commands::promote_gap::run(rest),
        "spec" => commands::spec::run(rest),
        "speed" => commands::speed::run(rest),
        "stage-crate" => commands::stage_crate::run(rest),
        "test-gem" => commands::test_gem::run(rest),
        "timings" => commands::timings::run(rest),
        other => Err(Error::new(format!("unknown command {other:?}\n\n{USAGE}"))),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if !e.reported {
                eprintln!("xtask: {e}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
