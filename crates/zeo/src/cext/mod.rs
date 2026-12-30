//! Building a gem's C extension.
//!
//! An extension arrives as `ext/**/*.c` plus an `extconf.rb`. Three steps
//! turn that into something loadable, and zeo owns all three:
//!
//! 1. Run `extconf.rb` under zeo, with `RbConfig::CONFIG` supplied by
//!    `crates/zeo/src/parse/shims/rbconfig.rb.in` and `mkmf` vendored from
//!    the same `ruby/ruby` pin as the headers. It writes a Makefile.
//! 2. Read that Makefile's variables ([`makefile`]) and compile and link
//!    from them ([`build`]), in parallel and without `make`.
//! 3. Hand the shared object to the loader.
//!
//! Step 2 refuses any Makefile carrying a rule mkmf did not write and runs
//! real `make` instead -- see [`build`] for why that is the right way round.

pub mod build;
pub mod declared;
#[cfg(feature = "capi")]
pub mod headers;
pub mod makefile;

use crate::home::ZeoHome;
use std::path::{Path, PathBuf};

/// Libraries zeo implements that a lockfile does not replace with the gem's
/// own release and its C extension.
///
/// A lockfile that names a gem zeo also implements normally gets the gem. For
/// these names that trade turns a working library into a broken one -- a
/// Gemfile.lock that merely LISTS `strscan`, which rdoc, rexml and racc all
/// pull in, stopped the program at its first scan -- so zeo's implementation
/// keeps the name and the gem report says so. Two reasons put a name here:
///
/// - The extension does not work through the C API yet. The sweep's
///   `XFAIL.json` says why, and
///   `the_builtin_answers_for_every_extension_the_sweep_cannot_run` holds
///   every such name to this list.
/// - The rest pass the sweep, which RETIRES zeo's copy first. A lockfile does
///   not, so the extension's methods would land on the class zeo's own rows
///   already fill (`Date::VERSION` is set twice).
///
/// `ZEO_DISABLE_BUILTIN=<name>` still retires zeo's copy and builds the
/// extension.
pub const BUILTIN_ANSWERS: &[&str] = &[
    "bigdecimal",
    "date",
    "digest",
    "openssl",
    "prism",
    "psych",
    "stringio",
    "strscan",
    "zlib",
];

/// MRI's headers, as `(include, config)`, fetched on the first call that
/// needs them (see [`headers`]).
///
/// A zeo built without the C API has no use for them: an extension it built
/// could never load.
pub fn header_dirs() -> Result<(PathBuf, PathBuf), String> {
    #[cfg(feature = "capi")]
    {
        let dirs = headers::ensure()?;
        Ok((dirs.include, dirs.config))
    }
    #[cfg(not(feature = "capi"))]
    {
        Err("this zeo was built without C extension support".into())
    }
}

/// Run `extconf.rb` in `dir` with `zeo`, so mkmf writes a Makefile.
///
/// zeo re-enters itself as a SUBPROCESS rather than compiling the file in
/// place, for the same reason rubygems does: an `extconf.rb` calls `exit`
/// freely, writes into the current directory, and installs constants and
/// globals a long-running process would then carry. A child gets its own of
/// each, and its exit status is the answer.
///
/// `zeo` is passed rather than read from `current_exe`, because the caller is
/// not always the binary -- a test is the harness, and spawning that with an
/// `extconf.rb` would run the test suite instead.
pub fn configure(zeo: &Path, dir: &Path, extconf: &Path, args: &[String]) -> Result<(), String> {
    configure_from_store(zeo, dir, extconf, args, None)
}

/// [`configure`] for a gem of the store at `gem_home`: its `extconf.rb` may
/// activate another gem there, as nokogiri's does `mini_portile2`.
fn configure_from_store(
    zeo: &Path,
    dir: &Path,
    extconf: &Path,
    args: &[String],
    gem_home: Option<&Path>,
) -> Result<(), String> {
    let (include, config) = header_dirs()?;
    let mut cmd = std::process::Command::new(zeo);
    if let Some(home) = gem_home {
        let inherited = std::env::var_os("GEM_PATH").unwrap_or_default();
        let paths = std::iter::once(home.to_path_buf())
            .chain(std::env::split_paths(&inherited).filter(|p| p != home));
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("GEM_PATH", joined);
        }
    }
    let out = cmd
        .arg(extconf)
        .args(args)
        .current_dir(dir)
        // The rbconfig shim reads these; without them it falls back to the
        // paths `build.rs` baked in, which only exist in the dev tree.
        .env("ZEO_CEXT_HDRDIR", &include)
        .env("ZEO_CEXT_ARCHHDRDIR", &config)
        .output()
        .map_err(|e| format!("running {}: {e}", extconf.display()))?;
    if out.status.success() && dir.join("Makefile").is_file() {
        return Ok(());
    }
    // extconf's own output is the whole diagnosis -- a `have_library` that
    // failed says which library, and nothing else can.
    Err(format!(
        "{} did not produce a Makefile\n{}{}",
        extconf.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// The `zeo` binary to run an `extconf.rb` with.
///
/// `current_exe` is right whenever zeo IS the running program, and wrong
/// whenever it is not -- under a test the running program is the harness, and
/// spawning that with an `extconf.rb` runs the test suite instead of
/// configuring anything. That is not a hypothetical: it is what this function
/// exists to have already gone wrong once.
///
/// So the exe is used only when it is actually named `zeo`. Otherwise the
/// binary is found beside it -- a test binary lives in
/// `target/<profile>/deps/`, and `target/<profile>/zeo` is the zeo that built
/// it -- and failing that, under the resolved home.
pub fn zeo_binary() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("finding the zeo binary: {e}"))?;
    if exe.file_stem().is_some_and(|s| s == "zeo") {
        return Ok(exe);
    }
    for up in [1usize, 2] {
        let mut dir = exe.clone();
        for _ in 0..up {
            dir.pop();
        }
        let cand = dir.join("zeo");
        if cand.is_file() {
            return Ok(cand);
        }
    }
    if let ZeoHome::Installed { payload, .. } = crate::home::zeo_home()
        && let Some(prefix) = payload.parent().and_then(std::path::Path::parent)
    {
        let cand = prefix.join("bin/zeo");
        if cand.is_file() {
            return Ok(cand);
        }
    }
    Err(format!(
        "cannot find the `zeo` binary to run an extconf.rb with (looked beside {})",
        exe.display()
    ))
}

/// Where an extension is BUILT, which is never the gem store.
///
/// mkmf and the compiler write a Makefile, a `.o` per source and the shared
/// object into the directory they run in. rubygems does that in place because
/// a gem directory is per-user and writable; a zeo gem store is neither -- it
/// is shared, often read-only, and a build that wrote into it would leave one
/// project's artifacts where another project reads them.
///
/// So the sources are COPIED into a cache directory keyed by the gem, the
/// bytes of its tree, and what builds it ([`build_key`]). A second compile of the same
/// gem finds the shared object already there and skips the build.
pub fn build_dir(gem: &str, key: &str) -> PathBuf {
    cache_root().join("cext").join(format!("{gem}-{key}"))
}

/// Copy `src` into `dst`, files and directories, leaving what is already
/// there. Used to stage a gem's `ext/` into the build directory.
fn stage(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        if from.is_dir() {
            stage(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// The cache key for one build: the gem's own bytes, the mkmf that configures
/// it and the headers it compiles against. A zeo that corrects a probe or
/// moves to newer headers must not be served the older zeo's shared object.
pub fn build_key(gem_dir: &Path) -> String {
    let mut hash = Fnv::new();
    hash.write(content_key(gem_dir).as_bytes());
    hash.write(crate::parse::MKMF_SOURCE.as_bytes());
    #[cfg(feature = "capi")]
    hash.write(headers::expected().include.as_os_str().as_encoded_bytes());
    hash.finish()
}

/// FNV-1a, for keys that name a directory.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn finish(&self) -> String {
        format!("{:016x}", self.0)
    }
}

/// A content key for an `ext/` tree: every file's relative path and bytes.
///
/// A modification time would be cheaper and wrong -- a gem re-unpacked from
/// its `.gem` gets fresh mtimes and identical bytes, and rebuilding then is
/// pure waste. Hashing the bytes also means an edited source rebuilds, which
/// is what a developer working on a gem needs.
pub fn content_key(dir: &Path) -> String {
    let mut hash = Fnv::new();
    // The key also names the platform: the dev tree's cache dir can be
    // shared across a container boundary (the Linux verification leg
    // mounts the repo), and a macOS `.bundle` served to a Linux process
    // is an "invalid ELF header" LoadError at require time.
    hash.write(std::env::consts::OS.as_bytes());
    hash.write(std::env::consts::ARCH.as_bytes());
    let mut files = Vec::new();
    collect(dir, dir, &mut files);
    files.sort();
    for rel in files {
        hash.write(rel.as_bytes());
        if let Ok(bytes) = std::fs::read(dir.join(&rel)) {
            hash.write(&bytes);
        }
    }
    hash.finish()
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().into_owned());
        }
    }
}

/// The user cache, which is where a build lands. Read from `zeo::home`'s own
/// resolution so an install and the dev tree agree.
fn cache_root() -> PathBuf {
    match crate::home::zeo_home() {
        ZeoHome::DevTree { root } => root.join("target/zeo-cext"),
        ZeoHome::Installed { cache, .. } | ZeoHome::Registry { cache } => cache.clone(),
    }
}

/// Configure and build `gem`'s extensions out of tree, and answer the
/// shared objects in `extconfs` order.
///
/// `gem_dir` is the gem's whole unpacked tree and `extconfs` are the
/// `extconf.rb` paths relative to it. The WHOLE tree is copied into the
/// cache and built there: an extconf freely reads its siblings (json's
/// loads `../simd/conf.rb`, prism's reads the gem's `include/` and
/// `src/`), so staging one extension directory starved those reads --
/// and the gem store is never written to.
pub fn build_out_of_tree(
    zeo: &Path,
    gem: &str,
    gem_dir: &Path,
    extconfs: &[String],
) -> Result<Vec<PathBuf>, String> {
    let key = build_key(gem_dir);
    let dir = build_dir(gem, &key);
    let products_in = |root: &Path| -> Option<Vec<PathBuf>> {
        extconfs
            .iter()
            .map(|e| product_of(&root.join(Path::new(e).parent()?)))
            .collect()
    };
    // An already-built product set with the same content key is the same
    // set, which is the whole reason the key hashes bytes.
    if let Some(found) = products_in(&dir) {
        return Ok(found);
    }
    // Two compiles may want the same extension at once -- parallel tests,
    // or two zeo processes sharing one cache. Each builds in a private
    // sibling and renames the finished directory into place, so `dir`
    // either holds a COMPLETE product set or nothing; a loser's rename
    // fails and it uses the winner's products. (Building in `dir` directly
    // let one process delete it out from under another mid-configure.)
    let scratch = dir.with_file_name(format!(
        "{}.build.{}",
        dir.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    stage(gem_dir, &scratch)
        .map_err(|e| format!("staging {gem} into {}: {e}", scratch.display()))?;
    // `<store>/gems/<name>-<version>`, in a store RubyGems laid out.
    let gem_home = gem_dir
        .parent()
        .filter(|gems| gems.ends_with("gems"))
        .and_then(Path::parent)
        .filter(|store| store.join("specifications").is_dir());
    for extconf in extconfs {
        let rel = Path::new(extconf);
        let ext_dir = scratch.join(rel.parent().unwrap_or_else(|| Path::new("")));
        let name = rel.file_name().unwrap_or_default();
        configure_from_store(zeo, &ext_dir, Path::new(name), &[], gem_home)?;
        build_extension(&ext_dir, jobs())?;
    }
    if std::fs::rename(&scratch, &dir).is_err() {
        // A directory without its products is not a winner's: a restored CI
        // cache keeps `target/`'s directories and drops their files. It
        // would block this rename for good, so it is replaced.
        if products_in(&dir).is_none() {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::rename(&scratch, &dir);
        }
        // Otherwise a winner's directory is there and ours is redundant.
        let _ = std::fs::remove_dir_all(&scratch);
    }
    products_in(&dir).ok_or_else(|| {
        format!(
            "built {gem}'s extensions but no shared object appeared in {}",
            dir.display()
        )
    })
}

/// The C and C++ files under `dir`, sorted.
fn c_sources(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files);
    files.sort();
    files
        .iter()
        .filter(|f| {
            let ext = Path::new(f).extension().and_then(|e| e.to_str());
            matches!(ext, Some("c" | "cc" | "cpp" | "cxx" | "h" | "hpp"))
        })
        .map(|f| dir.join(f))
        .collect()
}

/// The features the C under `dir` requires by a literal name, sorted: in an
/// `rb_require("...")`, or in a call of Ruby's own `require`, which openssl
/// makes because `rb_require` bypasses RubyGems.
///
/// A text scan: a call in a comment or behind an `#ifdef` counts too, which
/// costs that library's code in the binary and nothing else.
pub fn c_requires(dir: &Path) -> std::collections::BTreeSet<String> {
    c_sources(dir)
        .iter()
        .filter_map(|f| std::fs::read(f).ok())
        .flat_map(|bytes| required_in(&String::from_utf8_lossy(&bytes)))
        .collect()
}

fn required_in(text: &str) -> Vec<String> {
    let direct = text.split("rb_require").skip(1).filter_map(|after| {
        let arg = after.trim_start().strip_prefix('(')?.trim_start();
        arg.strip_prefix('"')?.split('"').next()
    });
    let through_ruby = text.split("\"require\"").skip(1).filter_map(|after| {
        let statement = after.split(';').next()?;
        statement.split('"').nth(1)
    });
    direct.chain(through_ruby).map(str::to_string).collect()
}

/// How many compiles to run at once.
///
/// The same width the rest of zeo's build uses, and bounded the same way: a
/// C compile is memory-hungry, and a 16-core machine running 16 of them
/// against a large `ext/` is how a build gets OOM-killed rather than fast.
pub fn jobs() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().min(8))
}

/// Build the extension whose Makefile is in `dir`, and answer the shared
/// object.
///
/// `jobs` bounds the parallel compiles. The `make` fallback gets the same
/// number through `-j`.
pub fn build_extension(dir: &Path, jobs: usize) -> Result<PathBuf, String> {
    let plan =
        build::Plan::of(dir).map_err(|e| format!("reading {}/Makefile: {e}", dir.display()))?;
    let product = match plan {
        Ok(plan) => plan.run(jobs).map_err(|e| e.to_string())?,
        Err(why) => {
            tracing::debug!("cext: running make in {} -- {why}", dir.display());
            build::run_make(dir, jobs).map_err(|e| e.to_string())?;
            product_of(dir).ok_or_else(|| {
                format!(
                    "make ran in {} and produced no shared object",
                    dir.display()
                )
            })?
        }
    };
    mark_built(&product)?;
    Ok(product)
}

/// Stamp `product` as zeo's own build, so a loader can tell it from a
/// shared object some other Ruby built.
///
/// A gem store is full of the other kind: `bundle install` leaves the
/// extension it compiled for CRuby beside the gem's Ruby
/// (`gems/erb-6.0.7/lib/erb/escape.bundle`), on the very load path a
/// runtime `require` searches. That object is machine code against CRuby's
/// object layout; loaded into zeo it runs until the first `RSTRING_PTR` and
/// then faults, with no name for what went wrong. zeo is source-compatible
/// and ABI-incompatible, so the rule is that only a shared object zeo built
/// is ever dlopened, and this sidecar is how a build says so.
fn mark_built(product: &Path) -> Result<(), String> {
    let marker = built_marker(product);
    std::fs::write(
        &marker,
        format!("built by zeo {}\n", env!("CARGO_PKG_VERSION")),
    )
    .map_err(|e| format!("writing {}: {e}", marker.display()))
}

/// The sidecar [`mark_built`] writes: `<product>.zeo`.
pub fn built_marker(product: &Path) -> PathBuf {
    let mut name = product.file_name().unwrap_or_default().to_os_string();
    name.push(".zeo");
    product.with_file_name(name)
}

/// The shared object a `make` run left behind. The Makefile names it in
/// `TARGET_SO`, so that is what is read rather than a directory scan -- a
/// scan would pick up a `.bundle` from an earlier build of a different gem.
pub fn product_of(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("Makefile")).ok()?;
    let name = makefile::Makefile::parse(&text).get("TARGET_SO");
    let path = dir.join(name.trim());
    path.is_file().then_some(path)
}
