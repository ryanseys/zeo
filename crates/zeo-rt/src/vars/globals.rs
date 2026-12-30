//! `$foo`-family global variables -- keyed `(box_id, name)`:
//! every `Ruby::Box` gets a fully SEPARATE global table with no fallback
//! layer at all, which is empirically faithful to CRuby's box model (a box
//! reads `nil` for a `$g` main set: its clone-on-first-read pulls from the
//! ROOT entry, which user code never writes -- variable.c:1050). Box 0 is
//! the root/main program. Same `LazyLock<Mutex<_>>` pattern as
//! `cvars`/`constants`/the Symbol interner.

use crate::FMap;
use crate::RubyValue;
use parking_lot::Mutex;
use std::borrow::Cow;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// Two-level (box -> name -> value): the inner map's `Box<str>` keys let a
/// read probe with the borrowed `&str` it was handed -- the pre-split
/// `(u32, String)` key forced a `String` allocation per READ, which is the
/// wrong side to pay on (reads dominate writes by orders of magnitude).
static GLOBALS: LazyLock<Mutex<crate::BoxScopedMap<RubyValue>>> =
    LazyLock::new(|| Mutex::new(FMap::default()));

/// Whether `$stdout`/`$stderr`/`$stdin` was ever ASSIGNED (any box): while
/// clear -- almost every program, forever -- `current_stdout`/`current_stderr`
/// skip the alias-resolve + globals lookup entirely and hand back the
/// singleton. Armed by every assignment path (including eval's); flips once,
/// never back, so "armed" just means "take the full lookup from now on".
static STDIO_REDIRECTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn stdio_redirected() -> bool {
    STDIO_REDIRECTED.load(Ordering::Acquire)
}

/// The same for the separators `$/`, `$,` and `$\\`, which are a newline and
/// two nils until a program says otherwise.
static SEPARATORS_CHANGED: AtomicBool = AtomicBool::new(false);

pub(crate) fn separators_changed() -> bool {
    SEPARATORS_CHANGED.load(Ordering::Acquire)
}

fn arm_for(target: &str) {
    match target {
        "$stdout" | "$stderr" | "$stdin" => STDIO_REDIRECTED.store(true, Ordering::Release),
        "$/" | "$," | "$\\" | "$-0" => SEPARATORS_CHANGED.store(true, Ordering::Release),
        _ => {}
    }
}

/// `alias $new $old` -- alias name -> the name whose STORAGE it shares.
///
/// A real alias, not a copy: the two names are one slot, and writing
/// EITHER is visible through the other (oracle-verified in both
/// directions -- `$orig = 9` makes `$copy` read 9, and `$copy = 7` makes
/// `$orig` read 7). So this resolves on every access rather than copying a
/// value at alias time.
///
/// Keyed `(box_id, name)` like `GLOBALS` itself, since an alias is
/// per-box state exactly as the variable is.
static ALIASES: LazyLock<Mutex<crate::BoxScopedMap<Box<str>>>> =
    LazyLock::new(|| Mutex::new(FMap::default()));

/// Whether `alias $new $old` has ever run. Every global READ and WRITE calls
/// `resolve`, which took the `ALIASES` mutex to discover that the map is
/// empty -- and it is empty in the overwhelming majority of programs, which
/// never write an alias at all. One relaxed load answers instead.
static ANY_ALIASES: AtomicBool = AtomicBool::new(false);

/// The name whose storage `name` actually refers to -- itself (borrowed,
/// the overwhelmingly common case) unless it was aliased. Chains are
/// followed (`alias $b $a; alias $c $b` makes all three one slot), with a
/// depth cap: real Ruby resolves the target AT ALIAS TIME, so a cycle
/// can't arise from Ruby source, but a cap beats hanging if one ever did.
fn resolve(box_id: u32, name: &'_ str) -> Cow<'_, str> {
    if !ANY_ALIASES.load(Ordering::Relaxed) {
        return Cow::Borrowed(name);
    }
    let aliases = ALIASES.lock();
    let Some(inner) = aliases.get(&box_id) else {
        return Cow::Borrowed(name);
    };
    let Some(first) = inner.get(name) else {
        return Cow::Borrowed(name);
    };
    let mut cur: &str = first;
    for _ in 0..15 {
        match inner.get(cur) {
            Some(target) => cur = target,
            None => break,
        }
    }
    Cow::Owned(cur.to_string())
}

/// `alias $new $old` -- makes `$new` name `$old`'s storage. The target is
/// resolved through any existing alias first, so every name in a chain
/// points at the one real slot.
pub fn global_alias(box_id: u32, new_name: &str, old_name: &str) {
    let target = resolve(box_id, old_name).into_owned();
    ALIASES
        .lock()
        .entry(box_id)
        .or_default()
        .insert(Box::from(new_name), target.into_boxed_str());
    // AFTER the insert: `resolve` reads the map only once this is set, so
    // arming it first could let a concurrent reader see an armed gate and an
    // empty map -- harmless here, but the other order needs no argument.
    ANY_ALIASES.store(true, Ordering::Release);
}

/// `trace_var`'s hooks: global name -> the commands to run whenever RUBY code
/// assigns it, NEWEST FIRST (the order CRuby fires them in). Keyed by the
/// spelling the program traced, before alias resolution, because that is the
/// name `untrace_var` names too.
static TRACERS: LazyLock<Mutex<FMap<Box<str>, Vec<RubyValue>>>> =
    LazyLock::new(|| Mutex::new(FMap::default()));

/// Whether `trace_var` has ever run. `fire_tracers` is on every Ruby-level
/// global ASSIGNMENT and took the `TRACERS` mutex to learn there are no
/// hooks. Never cleared by `untrace_var`: the flag only has to be
/// conservative, and a program that traced once is not a fast-path program.
static ANY_TRACERS: AtomicBool = AtomicBool::new(false);

// The globals whose hooks are running right now. A hook that assigns the
// variable it watches -- `trace_var(:$g) { $g = clamp($g) }` -- must not
// re-enter itself, which is the one thing this has to prevent.
std::thread_local! {
    static FIRING: std::cell::RefCell<Vec<Box<str>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `trace_var(name, command)` -- adds a hook. The newest runs first.
pub fn trace_var(name: &str, command: RubyValue) {
    TRACERS
        .lock()
        .entry(Box::from(name))
        .or_default()
        .insert(0, command);
    ANY_TRACERS.store(true, Ordering::Release);
}

/// Whether `name` carries any hook, which is what makes `untrace_var` on a
/// never-assigned global legal.
pub fn is_traced(name: &str) -> bool {
    TRACERS.lock().get(name).is_some_and(|v| !v.is_empty())
}

/// `untrace_var(name)` / `untrace_var(name, command)` -- drops every hook, or
/// just the one, and answers what it dropped.
pub fn untrace_var(name: &str, command: Option<&RubyValue>) -> Vec<RubyValue> {
    let mut tracers = TRACERS.lock();
    let Some(hooks) = tracers.get_mut(name) else {
        return Vec::new();
    };
    let Some(command) = command else {
        return std::mem::take(hooks);
    };
    // Identity, not `==`: two Procs with the same body are different commands,
    // and a Proc is what a command almost always is.
    let same = |h: &RubyValue| match (h, command) {
        (RubyValue::Proc(a), RubyValue::Proc(b)) => a.ptr_eq(b),
        (a, b) => {
            let id = crate::runtime_meta::value_identity(b);
            id.is_some() && crate::runtime_meta::value_identity(a) == id
        }
    };
    let (dropped, kept) = std::mem::take(hooks).into_iter().partition(same);
    *hooks = kept;
    dropped
}

/// Runs `name`'s hooks over the newly assigned `value`. A hook's own assignment
/// to the same variable is stored but fires nothing, so a clamping hook
/// terminates.
fn fire_tracers(name: &str, value: &RubyValue) -> Result<(), crate::Signal> {
    if !ANY_TRACERS.load(Ordering::Relaxed) {
        return Ok(());
    }
    let hooks = match TRACERS.lock().get(name) {
        Some(hooks) if !hooks.is_empty() => hooks.clone(),
        _ => return Ok(()),
    };
    if FIRING.with(|f| f.borrow().iter().any(|n| &**n == name)) {
        return Ok(());
    }
    FIRING.with(|f| f.borrow_mut().push(Box::from(name)));
    let result = hooks.iter().try_for_each(|hook| {
        crate::dispatch::send_value(
            hook,
            crate::Symbol::intern("call"),
            std::slice::from_ref(value),
            None,
        )
        .map(|_| ())
    });
    FIRING.with(|f| {
        f.borrow_mut().pop();
    });
    result
}

/// A global whose value lives somewhere other than the `$foo` table: the
/// exception being handled, the last child's status, the last match and the
/// pieces derived from it.
///
/// Codegen reads these directly at their own spellings, which is faster and
/// is where `$1`/`$&` already went. This registry is what makes an ALIAS of
/// one read the same place -- `require "English"` names every one of them,
/// and an alias resolves to a NAME, which then lands here.
enum Special {
    /// `$!`
    ErrorInfo,
    /// `$@` -- the backtrace of `$!`, not a slot of its own.
    ErrorPosition,
    /// `$?`
    ChildStatus,
    /// `$~`
    MatchData,
    /// `$&` is group 0; `$1`..`$n` are the rest.
    Group(usize),
    /// `` $` ``
    PreMatch,
    /// `$'`
    PostMatch,
    /// `$+`
    LastGroup,
    /// `$_` -- the last line `gets` read.
    LastLine,
    /// `$.` -- the number of the last line read from any stream.
    LastLineno,
}

static LAST_LINENO: AtomicI64 = AtomicI64::new(0);

std::thread_local! {
    static LAST_LINE: std::cell::RefCell<RubyValue> = const { std::cell::RefCell::new(RubyValue::Nil) };
}

/// Set `$_`, which each thread has its own of.
pub fn set_last_line(line: RubyValue) {
    // The old line is dropped after the borrow ends.
    let _old = LAST_LINE.with(|l| l.replace(line));
}

/// `$_`.
pub fn last_line() -> RubyValue {
    LAST_LINE.with(|l| l.borrow().clone())
}

/// Set `$.`.
pub fn set_last_lineno(n: i64) {
    LAST_LINENO.store(n, Ordering::Relaxed);
}

fn special_of(name: &str) -> Option<Special> {
    Some(match name {
        "$!" => Special::ErrorInfo,
        "$@" => Special::ErrorPosition,
        "$?" => Special::ChildStatus,
        "$~" => Special::MatchData,
        "$&" => Special::Group(0),
        "$`" => Special::PreMatch,
        "$'" => Special::PostMatch,
        "$+" => Special::LastGroup,
        "$_" => Special::LastLine,
        "$." => Special::LastLineno,
        // `$1`.. -- and NOT `$0`, which is the program name.
        _ => match name.strip_prefix('$')?.parse::<usize>() {
            Ok(n) if n > 0 => Special::Group(n),
            _ => return None,
        },
    })
}

fn special_get(special: Special) -> RubyValue {
    match special {
        Special::ErrorInfo => crate::current_exception().unwrap_or(RubyValue::Nil),
        Special::ErrorPosition => match crate::current_exception() {
            Some(exc) => {
                crate::dispatch::send_value(&exc, crate::symbol::wk::backtrace(), &[], None)
                    .unwrap_or(RubyValue::Nil)
            }
            None => RubyValue::Nil,
        },
        Special::ChildStatus => crate::last_child_status(),
        Special::MatchData => crate::last_match(),
        Special::Group(n) => crate::last_match_group(n),
        Special::PreMatch => crate::last_match_pre(),
        Special::PostMatch => crate::last_match_post(),
        Special::LastGroup => crate::last_match_last_group(),
        Special::LastLine => last_line(),
        Special::LastLineno => RubyValue::Int(LAST_LINENO.load(Ordering::Relaxed)),
    }
}

/// Every global name this box can answer: the ones with a stored value, plus
/// the specials, which read from the runtime rather than the store and so are
/// never in it. What `Kernel#global_variables` reports.
pub fn defined_globals() -> Vec<String> {
    const SPECIALS: &[&str] = &["$!", "$@", "$?", "$~", "$&", "$`", "$'", "$+", "$_", "$."];
    let mut names: Vec<String> = SPECIALS.iter().map(|s| (*s).to_string()).collect();
    if let Some(m) = GLOBALS.lock().get(&0) {
        names.extend(m.keys().map(|k| k.to_string()));
    }
    names.sort();
    names.dedup();
    names
}

/// `nil` for a `$foo` never yet written IN THIS BOX -- matches real Ruby's
/// own behavior for reading a global before any assignment ran (no
/// `NameError`, unlike an unset constant -- see `constants::const_get`'s
/// docs for that distinction).
pub fn global_get(box_id: u32, name: &str) -> RubyValue {
    let target = resolve(box_id, name);
    if let Some(special) = special_of(&target) {
        return special_get(special);
    }
    GLOBALS
        .lock()
        .get(&box_id)
        .and_then(|m| m.get(target.as_ref()))
        .cloned()
        .unwrap_or(RubyValue::Nil)
}

/// The plain store, for the runtime's own seeding (`$0`, `$/`, ...) and the
/// eval's assignments, which never target a [`Special`] at a read-only
/// spelling. Ruby-level assignment goes through [`global_assign`].
pub fn global_set(box_id: u32, name: &str, value: RubyValue) {
    let target = resolve(box_id, name);
    arm_for(&target);
    store(box_id, target, value);
}

/// The stdio seeder's non-arming store: the initial `$stdout = <singleton>`
/// must not flip [`STDIO_REDIRECTED`], or the fast path would never exist.
pub(crate) fn seed_global(box_id: u32, name: &str, value: RubyValue) {
    store(box_id, Cow::Borrowed(name), value);
}

fn store(box_id: u32, target: Cow<'_, str>, value: RubyValue) {
    let mut globals = GLOBALS.lock();
    let slot = globals.entry(box_id).or_default();
    // Probe before inserting: a global is REASSIGNED far more often than it is
    // first created, and `insert` would mint a fresh `Box<str>` key on every
    // write only to drop the existing one.
    match slot.get_mut(target.as_ref()) {
        Some(existing) => *existing = value,
        None => {
            slot.insert(target.into_owned().into_boxed_str(), value);
        }
    }
}

/// `$g = value` as written in Ruby. Assigning a read-only special is a
/// `NameError` naming the spelling the program used, so an alias reports
/// itself (`$MATCH is a read-only variable`) rather than its target. At their
/// own spellings these are SyntaxErrors that prism rejects before lowering,
/// which is why only the aliased path can reach here.
pub fn global_assign(box_id: u32, name: &str, value: RubyValue) -> Result<(), crate::Signal> {
    let target = resolve(box_id, name);
    match special_of(&target) {
        None => {
            arm_for(&target);
            // `$VERBOSE` keeps only three states: ruby's setter passes `nil`
            // through and folds everything else to `true`/`false` by
            // truthiness, so `$VERBOSE = 1` reads back as `true`.
            let value = match &*target {
                "$VERBOSE" => match value {
                    RubyValue::Nil => RubyValue::Nil,
                    other => RubyValue::Bool(other.truthy()),
                },
                _ => value,
            };
            store(box_id, target, value.clone());
            // AFTER the store: a hook reads the variable it watches.
            fire_tracers(name, &value)
        }
        Some(Special::MatchData) => {
            crate::set_last_match(match value {
                RubyValue::MatchData(m) => Some(m),
                _ => None,
            });
            Ok(())
        }
        Some(Special::ErrorPosition) => match crate::current_exception() {
            Some(exc) => crate::builtins::exception::apply_custom_backtrace(&exc, &value),
            None => Err(crate::builtins::arg_error!("$! not set")),
        },
        Some(Special::LastLine) => {
            set_last_line(value);
            Ok(())
        }
        Some(Special::LastLineno) => {
            set_last_lineno(crate::builtins::io::lineno_of(&value)?);
            Ok(())
        }
        Some(_) => Err(crate::builtins::name_error!(
            "{name} is a read-only variable"
        )),
    }
}

/// The globals that CRuby gives a meaningful default: `$/` (the input record
/// separator) starts as `"\n"`, and `$0`/`$PROGRAM_NAME` (one aliased slot,
/// writing either changes both -- CRuby's rule) start as the program path.
/// For a compiled binary that is the executable itself -- the honest
/// analogue of CRuby's script path (corpus assertions are portable:
/// `.length > 0`-style, never the exact text). The other punctuation
/// globals (`$;`, `$,`, ...) start nil, which the unset read already
/// answers. Called once at bootstrap.
pub fn seed_default_globals() {
    seed_global(0, "$/", RubyValue::Str(crate::string_new("\n".to_string())));
    // `$VERBOSE` is FALSE by default, not nil: nil is the third state (`-W0`,
    // "suppress even the ordinary warnings"), and an unset read would answer it.
    global_set(0, "$VERBOSE", RubyValue::Bool(false));
    let prog = crate::exec::program_args()
        .into_iter()
        .next()
        .unwrap_or_default();
    global_set(0, "$0", RubyValue::Str(crate::string_new(prog)));
    global_alias(0, "$PROGRAM_NAME", "$0");
    global_set(0, "$$", RubyValue::Int(i64::from(std::process::id())));

    // Real Arrays, but empty, and they stay that way: every `require` in a
    // compiled program was resolved at COMPILE time, so there is no runtime
    // search path for a push to affect and no feature list to append to.
    // Seeding them as Arrays is what lets the near-universal
    // `$LOAD_PATH.unshift File.dirname(__FILE__)` preamble run instead of
    // raising on nil.
    global_set(
        0,
        "$LOAD_PATH",
        RubyValue::Array(crate::array_new(Vec::new())),
    );
    global_alias(0, "$:", "$LOAD_PATH");
    global_alias(0, "$-I", "$LOAD_PATH");
    global_set(
        0,
        "$LOADED_FEATURES",
        RubyValue::Array(crate::array_new(Vec::new())),
    );
    global_alias(0, "$\"", "$LOADED_FEATURES");
}

/// Seeds a freshly minted box's own globals. Oracle-verified against
/// CRuby: `$LOAD_PATH` is a COPY of the creating box's (so a later
/// `unshift` on either is invisible to the other) and `$LOADED_FEATURES`
/// is EMPTY -- no feature main loaded counts as loaded in a new box.
pub fn seed_box_globals(box_id: u32) {
    let paths: Vec<RubyValue> = match global_get(0, "$LOAD_PATH") {
        RubyValue::Array(a) => a.lock().iter().cloned().collect(),
        _ => Vec::new(),
    };
    global_set(
        box_id,
        "$LOAD_PATH",
        RubyValue::Array(crate::array_new(paths)),
    );
    global_alias(box_id, "$:", "$LOAD_PATH");
    global_alias(box_id, "$-I", "$LOAD_PATH");
    global_set(
        box_id,
        "$LOADED_FEATURES",
        RubyValue::Array(crate::array_new(Vec::new())),
    );
    global_alias(box_id, "$\"", "$LOADED_FEATURES");
}

/// Fills `$LOADED_FEATURES` with what ruby has loaded before the program's
/// first line -- called once from generated `main()`, after
/// `seed_default_globals`.
///
/// Everything the program itself requires appends at its own document
/// position instead ([`crate::features::feature_loaded`], CRuby's
/// `rb_provide_feature`). Its one functional use is
/// [`crate::builtins::kernel::feature_already_loaded`], which lets a DYNAMIC
/// require of an already-loaded path answer `false` instead of raising.
pub fn seed_loaded_features(paths: &[&str]) {
    let values = paths
        .iter()
        .map(|p| RubyValue::Str(crate::string_new((*p).to_string())))
        .collect();
    global_set(
        0,
        "$LOADED_FEATURES",
        RubyValue::Array(crate::array_new(values)),
    );
}

/// Fills `$LOAD_PATH` -- called once from generated `main()`, after
/// `seed_default_globals`.
///
/// The first `n_search` entries are the compile-time require-search roots
/// (`-I` + `RUBYLIB`, as given); the rest are the roots of the gems zeo
/// compiled in, which CRuby's `$LOAD_PATH` also names once RubyGems activates
/// them. Code that READS the array needs real directories in it -- rspec's
/// `RubyProject` inspects it, and `IRB::Locale#find` scans it for a file it
/// then loads. Every entry is searchable by MAIN's run-time require: a
/// feature the compile carried answers out of the unit table before any
/// disk walk, and a file the compile never saw (a C extension's own
/// `rb_require` of a gem lib file) has only the disk. A `Ruby::Box`'s
/// require still skips the bundled tail (see [`bundled_root`]): a box
/// compiling a bundled gem's Ruby half from disk builds a second,
/// half-native copy inside the box.
pub fn seed_load_path(paths: &[&str], n_search: usize) {
    let values = paths
        .iter()
        .map(|p| RubyValue::Str(crate::string_new((*p).to_string())))
        .collect();
    global_set(0, "$LOAD_PATH", RubyValue::Array(crate::array_new(values)));
    let _ = BUNDLED_ROOTS.set(
        paths[n_search.min(paths.len())..]
            .iter()
            .map(|p| (*p).to_string())
            .collect(),
    );
}

/// The `$LOAD_PATH` tail of bundled-gem roots -- see [`seed_load_path`].
/// Empty for a program with no bundled gems, and empty in this crate's own
/// tests, where nothing seeds it.
static BUNDLED_ROOTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Whether `root` is a bundled gem's root, which a `Ruby::Box`'s require
/// must not compile from.
pub fn bundled_root(root: &str) -> bool {
    BUNDLED_ROOTS
        .get()
        .is_some_and(|roots| roots.iter().any(|r| r == root))
}

/// Appends one feature to `$LOADED_FEATURES` -- what a unit loaded at RUNTIME
/// records, so a second `require` of it answers `false` (see
/// [`crate::features::load_feature`]).
/// Whether this box's `$LOADED_FEATURES` already names `entry` -- what makes
/// a second `require` of one feature record nothing.
pub fn loaded_feature_recorded(box_id: u32, entry: &str) -> bool {
    let RubyValue::Array(a) = global_get(box_id, "$LOADED_FEATURES") else {
        return false;
    };

    a.lock().iter().any(|v| match v {
        RubyValue::Str(s) => s.lock().to_utf8_lossy() == entry,
        _ => false,
    })
}

/// Every string in this box's `$LOADED_FEATURES`, in order.
pub fn loaded_features_in(box_id: u32) -> Vec<String> {
    let RubyValue::Array(a) = global_get(box_id, "$LOADED_FEATURES") else {
        return Vec::new();
    };
    a.lock()
        .iter()
        .filter_map(|v| match v {
            RubyValue::Str(s) => Some(s.lock().to_utf8_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// [`append_loaded_feature`] for a BOX -- each box has its own list, so a
/// file it loads counts as loaded there and nowhere else.
pub fn append_loaded_feature_in(box_id: u32, name: &str) {
    if let RubyValue::Array(a) = global_get(box_id, "$LOADED_FEATURES") {
        a.lock()
            .push(RubyValue::Str(crate::string_new(name.to_string())));
    }
}

/// Whether box `box_id`'s `$LOADED_FEATURES` has `path`, spelled in full.
pub(crate) fn loaded_feature_listed(box_id: u32, path: &str) -> bool {
    match global_get(box_id, "$LOADED_FEATURES") {
        RubyValue::Array(a) => a
            .lock()
            .iter()
            .any(|f| matches!(f, RubyValue::Str(s) if s.lock().to_utf8_lossy() == path)),
        _ => false,
    }
}

/// Whether `name` has ever been assigned in this box -- backs
/// `defined?($g)`, which answers `"global-variable"` only for an assigned
/// user global and `nil` for one that was never written (unlike `global_get`,
/// which reads any unset global as `nil`). Predefined special globals
/// (`$!`, `$~`, ...) are handled by the caller and never reach here at their
/// own spellings.
///
/// An ALIAS is defined from the moment it is created, whatever its target
/// currently reads: `defined?($MATCH)` is `"global-variable"` before any
/// match has run, where `defined?($&)` is nil. Oracle-verified.
pub fn global_defined(box_id: u32, name: &str) -> bool {
    if ALIASES
        .lock()
        .get(&box_id)
        .is_some_and(|m| m.contains_key(name))
    {
        return true;
    }
    let target = resolve(box_id, name);
    GLOBALS
        .lock()
        .get(&box_id)
        .is_some_and(|m| m.contains_key(target.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int_of(v: RubyValue) -> Option<i64> {
        match v {
            RubyValue::Int(i) => Some(i),
            _ => None,
        }
    }

    /// The property the alias table exists for, and the one a
    /// copy-at-alias-time implementation would fail: ONE slot, two names,
    /// and a write through EITHER is visible through the other.
    /// Oracle-verified in both directions.
    #[test]
    fn an_alias_shares_storage_bidirectionally() {
        global_set(0, "$g_orig", RubyValue::Int(5));
        global_alias(0, "$g_copy", "$g_orig");
        assert_eq!(int_of(global_get(0, "$g_copy")), Some(5));
        // write through the ALIAS -> visible via the original
        global_set(0, "$g_copy", RubyValue::Int(7));
        assert_eq!(int_of(global_get(0, "$g_orig")), Some(7));
        // ...and write through the ORIGINAL -> visible via the alias
        global_set(0, "$g_orig", RubyValue::Int(9));
        assert_eq!(int_of(global_get(0, "$g_copy")), Some(9));
    }

    /// Aliasing a never-assigned global is legal; both names then read nil,
    /// and a later write through the target shows up.
    #[test]
    fn aliasing_an_unset_global_is_legal() {
        global_alias(0, "$g_b", "$g_never_set");
        assert!(matches!(global_get(0, "$g_b"), RubyValue::Nil));
        global_set(0, "$g_never_set", RubyValue::Int(1));
        assert_eq!(int_of(global_get(0, "$g_b")), Some(1));
    }

    /// A chain collapses to the one real slot: `alias $c $b` where `$b` is
    /// already an alias of `$a` makes all three the same storage. The
    /// target is resolved AT ALIAS TIME, mirroring Ruby.
    #[test]
    fn alias_chains_collapse_to_one_slot() {
        global_set(0, "$g_a", RubyValue::Int(1));
        global_alias(0, "$g_b2", "$g_a");
        global_alias(0, "$g_c2", "$g_b2");
        global_set(0, "$g_c2", RubyValue::Int(42));
        assert_eq!(int_of(global_get(0, "$g_a")), Some(42));
        assert_eq!(int_of(global_get(0, "$g_b2")), Some(42));
    }

    /// Aliases are per-box, exactly like the table they indirect into --
    /// box 1 aliasing a name must not touch box 0's reading of it.
    #[test]
    fn aliases_are_per_box() {
        global_set(0, "$g_box", RubyValue::Int(1));
        global_set(1, "$g_box", RubyValue::Int(2));
        global_alias(1, "$g_box_alias", "$g_box");
        assert_eq!(int_of(global_get(1, "$g_box_alias")), Some(2));
        // Box 0 never saw the alias at all.
        assert!(matches!(global_get(0, "$g_box_alias"), RubyValue::Nil));
    }
}
