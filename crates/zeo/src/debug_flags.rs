//! One dial for the compiler's debug escape hatches and verification nets:
//! `ZEO_DEBUG=<flag>[,<flag>...]`, parsed once per process.
//!
//! One spelling, discoverable in one place. An unknown flag warns rather
//! than erroring: a debug dial must never make a production compile fail,
//! but a typo silently doing nothing costs real debugging time.

use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(crate) enum DebugFlag {
    /// `runtime-struct`: turn off compile-time `Struct.new` lowering.
    RuntimeStruct,
    /// `strict-ambiguous-require`: hard error when a feature resolves in
    /// more than one gem, instead of first-wins with a warning.
    StrictAmbiguousRequire,
    /// `verify-class-index`: shadow-compare every `class_in_scope` answer
    /// against a linear scan of every class.
    VerifyClassIndex,
    /// `no-typed-calls`: turn off every TyKind-driven emission (typed
    /// direct calls, unboxed locals) -- the differential-oracle kill
    /// switch. Reserved ahead of the folds so the oracle leg is proven
    /// green BEFORE the first fold lands; a wrong static type is a
    /// miscompile, and this flag is what the on-vs-off diff toggles.
    NoTypedCalls,
    /// `no-package-sweep`: refuse the package-wide unit demand a computed
    /// `require` falls back on. Speculative compilation is the largest
    /// single input to a binary's size -- one `require ENV["X"]` compiles
    /// its whole package -- and this is the only way to price it: compile
    /// once with and once without, and diff `--dump=units`. The program it
    /// produces may raise `LoadError` where the swept one would not, so it
    /// measures rather than ships.
    NoPackageSweep,
    /// `packaged-ids`: force the Packaged id mode program-wide, with an
    /// identity id-translation table -- every class-id immediate becomes
    /// a table load, exactly as in a package object. The bench upper
    /// bound for separate compilation's id indirection: compile once with
    /// and once without, and compare the bank.
    PackagedIds,
    /// `outline-frames`: emit the CALL form of every frame push, pop and
    /// pool mark instead of the inline one. The inline protocol is the
    /// largest per-method cost in an emitted body -- a `def m; 1; end`
    /// whose work is two instructions -- and this prices it: compile once
    /// with and once without, and diff the binary and the bench.
    OutlineFrames,
    /// `trace-typed`: print every typed-call-site nomination, every extern
    /// (package-interface) method declaration, and each direct-send gate's
    /// verdict to stderr. The instrument the packaged devirtualization
    /// tests read -- a disassembly cannot see an address-materialized call.
    TraceTyped,
    /// `no-auto-package`: keep a linking compile from consulting or filling
    /// the first-use package cache (`zeo::packages::autopkg`) -- every bundled gem
    /// splices from source, today's whole-program path exactly. The
    /// spliced side of the spliced-vs-packaged differential, and the
    /// escape hatch when the package tier is suspected.
    NoAutoPackage,
}

const NAMES: &[(&str, DebugFlag)] = &[
    ("runtime-struct", DebugFlag::RuntimeStruct),
    (
        "strict-ambiguous-require",
        DebugFlag::StrictAmbiguousRequire,
    ),
    ("verify-class-index", DebugFlag::VerifyClassIndex),
    ("no-typed-calls", DebugFlag::NoTypedCalls),
    ("no-package-sweep", DebugFlag::NoPackageSweep),
    ("packaged-ids", DebugFlag::PackagedIds),
    ("outline-frames", DebugFlag::OutlineFrames),
    ("trace-typed", DebugFlag::TraceTyped),
    ("no-auto-package", DebugFlag::NoAutoPackage),
];

/// Whether `flag` was named in `ZEO_DEBUG`.
pub(crate) fn debug(flag: DebugFlag) -> bool {
    static BITS: OnceLock<u32> = OnceLock::new();
    let bits = *BITS.get_or_init(|| {
        let Ok(raw) = std::env::var("ZEO_DEBUG") else {
            return 0;
        };
        let mut bits = 0u32;
        for tok in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            match NAMES.iter().find(|(name, _)| *name == tok) {
                Some((_, f)) => bits |= 1 << (*f as u32),
                None => eprintln!(
                    "zeo: ZEO_DEBUG: unknown flag `{tok}` (known: {})",
                    NAMES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                ),
            }
        }
        bits
    });
    bits & (1 << (flag as u32)) != 0
}

/// The builtin class tables `ZEO_DEBUG_DROP_TABLE` names -- one symbol, or a
/// comma-separated list.
///
/// A VALUE rather than a bit, so it sits beside [`debug`] rather than in it.
/// It exists for one job: linking `puts 1` once per table with that table
/// dropped and diffing the binary, which is exact per-table attribution and
/// cannot be got any other way. A LIST prices a whole set
/// at once, which is the only way to see what the columns share: they
/// overlap, because two tables can root the same code.
///
/// Safe precisely because a missing table is LOUD: `builtins::
/// registered_table` aborts naming the class rather than answering
/// `NoMethodError` for every row it has. Dropping one cannot produce a
/// quietly wrong program.
pub(crate) fn dropped_tables() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        std::env::var("ZEO_DEBUG_DROP_TABLE")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/// The libraries `ZEO_DEBUG_RUNTIME_LOAD` names -- one feature, or a
/// comma-separated list.
///
/// A VALUE rather than a bit, for the same reason as [`dropped_tables`]: a
/// bit has no room for a name.
///
/// It answers one question, and it is the question every loader bug in this
/// area has had to answer first: is the failure the COMPILER's or the
/// LIBRARY's? A named feature gets no compile-time verdict, so its require
/// survives lowering and loads through `Kernel#require` at run time, against
/// the `$LOAD_PATH` the running program actually holds. If the library then
/// works, the compile-time loader is what to fix; if it fails the same way,
/// the runtime or the library is, and no amount of splice-order work will
/// help.
///
/// The whole library goes, not just the entry file: nothing demands its
/// units, so none of its files is compiled in at all.
pub(crate) fn loads_at_runtime(feature: &str) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        std::env::var("ZEO_DEBUG_RUNTIME_LOAD")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    });
    // `rubygems` names `rubygems/version` too. A library is deferred whole or
    // not at all: deferring the entry file while compiling its parts in would
    // measure neither half.
    names.iter().any(|n| {
        feature == n
            || feature
                .strip_prefix(n.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Whether `ZEO_DISABLE_BUILTIN` retires zeo's own implementation of
/// `feature`, so the `require` resolves to the real gem instead.
///
/// zeo REIMPLEMENTS a number of default gems in Rust -- psych, strscan,
/// syslog, fiddle, io-console, json. Each is faster and needs no C toolchain,
/// and each is also a second implementation of a library that upstream keeps
/// releasing, which zeo then has to keep chasing. Whether to keep any of them
/// is a question that can only be answered by RUNNING the alternative, and
/// until this dial there was no way to: `is_builtin_feature` short-circuited
/// every require of these names before the gem store was ever consulted.
///
/// A name here removes zeo's answer for that one library. The require then
/// resolves like any other -- to a lockfile's gem, or to a `LoadError` when
/// nothing supplies it, which is itself the honest answer. `all` retires
/// every one at once, which is what the eventual deletion would look like.
///
/// This is the measuring instrument for that deletion, not a shipping
/// feature: it changes which implementation a program runs.
///
/// A library's parts go with it: `digest` retires `digest/sha2` too, whose
/// classes the gem's own extension defines.
pub(crate) fn builtin_disabled(feature: &str) -> bool {
    let d = disabled();
    d.all || d.features.iter().any(|n| names_feature(n, feature))
}

/// Whether `feature` is the library `name` or one of its parts.
fn names_feature(name: &str, feature: &str) -> bool {
    feature
        .strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether `ZEO_DISABLE_BUILTIN` retires a library zeo provides in Ruby
/// alone -- an ext-tier package with no gated native half (`fiddle`).
///
/// It has no builtin FEATURE to name, so the dial keeps the spelling as
/// given and the loader matches it against its package names. A name the
/// loader can match against nothing is what [`disabled_unmatched`] reports.
pub(crate) fn ruby_half_disabled(name: &str) -> bool {
    let d = disabled();
    d.all || d.others.iter().any(|n| n == name)
}

/// The dial's spellings that named no builtin feature, for the loader to
/// hold against its package names and warn about the rest -- the loader
/// knows the packages, this module does not.
pub(crate) fn disabled_unmatched() -> &'static [String] {
    &disabled().others
}

/// `ZEO_DISABLE_BUILTIN`, parsed once.
struct Disabled {
    all: bool,
    /// Canonical feature names of gated builtins.
    features: Vec<String>,
    /// Every other spelling, verbatim, for the loader to match.
    others: Vec<String>,
}

fn disabled() -> &'static Disabled {
    static DIAL: OnceLock<Disabled> = OnceLock::new();
    DIAL.get_or_init(|| {
        disabled_builtins_from(&std::env::var("ZEO_DISABLE_BUILTIN").unwrap_or_default())
    })
}

/// `ZEO_DISABLE_BUILTIN`'s value, split into canonical FEATURE names and
/// the rest.
///
/// The dial keys on the feature, but a user reaches for the GEM: rubygems
/// spells `io/console`'s gem `io-console`, and that is what `Gemfile.lock`
/// and `gem list` show. `ZEO_DISABLE_BUILTIN=io-console` therefore named
/// nothing and did nothing, and the run looked exactly like a working one --
/// zeo's own copy still answered the require. Both spellings are accepted.
/// A name matching neither is kept for the loader, which warns when it
/// matches no package either -- never silently, because a typo that
/// retires nothing looks exactly like a working run.
fn disabled_builtins_from(raw: &str) -> Disabled {
    let mut d = Disabled {
        all: false,
        features: Vec::new(),
        others: Vec::new(),
    };
    for name in raw.split(',').map(str::trim).filter(|v| !v.is_empty()) {
        if name == "all" {
            d.all = true;
            continue;
        }
        if zeo_abi::is_builtin_feature(name) {
            d.features.push(name.to_string());
            continue;
        }
        let as_feature = name.replace('-', "/");
        if zeo_abi::is_builtin_feature(&as_feature) {
            d.features.push(as_feature);
            continue;
        }
        d.others.push(name.to_string());
    }
    d
}

/// The warning for a dial spelling that retired nothing, with the nearest
/// builtin names as the hint. Emitted by the loader once it has held the
/// spelling against its packages.
pub(crate) fn warn_unmatched_disable(name: &str) {
    let near: Vec<&str> = crate::lower::features::builtin_feature_names()
        .filter(|f| f.contains(name) || name.contains(f))
        .collect();
    let hint = if near.is_empty() {
        "`all` retires every one".to_string()
    } else {
        format!("did you mean {}?", near.join(", "))
    };
    tracing::warn!("ZEO_DISABLE_BUILTIN=`{name}` names no builtin zeo provides; {hint}");
}

#[cfg(test)]
mod tests {
    use super::disabled_builtins_from;

    /// The dial keys on the feature; a user reads the GEM name off the
    /// lockfile. Both spellings must retire the same builtin.
    #[test]
    fn the_gem_spelling_and_the_feature_spelling_both_name_one_builtin() {
        assert_eq!(
            disabled_builtins_from("io/console").features,
            ["io/console"]
        );
        assert_eq!(
            disabled_builtins_from("io-console").features,
            ["io/console"]
        );
        assert_eq!(disabled_builtins_from("json").features, ["json"]);
    }

    /// A name matching no builtin feature is never mistaken for one: it
    /// goes to the loader verbatim, which matches it against its packages
    /// (`fiddle`) and warns about the rest. `all` is a flag.
    #[test]
    fn a_name_that_matches_no_builtin_goes_to_the_loader_verbatim() {
        let d = disabled_builtins_from("jsonn");
        assert!(d.features.is_empty());
        assert_eq!(d.others, ["jsonn"]);
        let d = disabled_builtins_from("");
        assert!(d.features.is_empty() && d.others.is_empty() && !d.all);
        assert!(disabled_builtins_from("all").all);
        // The good names in a mixed list still take effect.
        let d = disabled_builtins_from("fiddle, json ,yyy");
        assert_eq!(d.features, ["json"]);
        assert_eq!(d.others, ["fiddle", "yyy"]);
    }
}
