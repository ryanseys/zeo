//! `ENV` (CRuby hash.c's env section) -- the process environment.
//!
//! NOT a Hash, despite the interface: `ENV.class` is `Object` in real Ruby
//! (oracle-verified), because ENV is a lone singleton object with
//! Hash-shaped methods, not a Hash instance. Modelling it as a Hash would
//! get `ENV.class` wrong AND snapshot the environment at startup, so
//! `ENV["X"]` would miss a later `ENV["X"] = ...` made through any other
//! path. This reads `std::env` live on every access instead.
//!
//! Its methods hang off the object's own class rather than a table keyed by
//! class: `ENV.class == Object` means a class-keyed table would apply to
//! every plain Object in the program. So `REnv` implements the lookup
//! itself and dispatch probes it by IDENTITY (see `dispatch::send_in`).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::sync::{Arc, LazyLock};

use crate::builtins::{arg_error, convert, type_error};
use crate::dispatch::{RObj, RubyObject};
use crate::{RubyValue, Signal};
use zeo_abi::{ClassId, OBJECT_CLASS};
use zeo_macros::ruby_class;

/// The ENV singleton's payload -- stateless: every method reads or writes
/// the real process environment at call time.
pub struct REnv;

impl RubyObject for REnv {
    // `Object`, not a class of its own -- see the module docs.
    fn class_id(&self) -> ClassId {
        OBJECT_CLASS
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_rc(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }
    fn is_frozen(&self) -> bool {
        false
    }
    fn set_frozen(&self) {}
    fn ivar_values(&self) -> Vec<RubyValue> {
        Vec::new()
    }
    fn dup_object(&self, _copy_frozen: bool) -> RObj {
        Arc::new(REnv)
    }
}

pub fn env_value() -> RubyValue {
    static V: LazyLock<RubyValue> = LazyLock::new(|| RubyValue::Object(Arc::new(REnv)));
    V.clone()
}

/// Whether `o` IS the ENV singleton -- how dispatch decides to consult
/// `lookup` (identity, since ENV shares `Object` with every other plain
/// object; see the module docs). A pointer compare against the singleton's
/// data address, so the dispatch hot path pays neither a `TypeId` downcast
/// nor a boxed `RubyValue`.
pub fn is_env_obj(o: &crate::dispatch::RObj) -> bool {
    static ADDR: LazyLock<usize> = LazyLock::new(|| match env_value() {
        RubyValue::Object(o) => Arc::as_ptr(&o) as *const () as usize,
        _ => 0,
    });
    Arc::as_ptr(o) as *const () as usize == *ADDR
}

/// Whether ENV itself answers `name`: one of its own rows, or one of the
/// `Enumerable` ones its singleton class includes.
pub(crate) fn answers(name: &str) -> bool {
    lookup(name).is_some()
        || crate::builtins::class_table(zeo_abi::ENUMERABLE_CLASS)
            .is_some_and(|table| table(name).is_some())
}

pub fn seed_env() {
    crate::constants::const_set(0, "ENV", env_value());
}

/// A name or a value as the bytes `setenv(3)` takes -- `get_env_cstr`'s rules.
///
/// Both words are `StringValue`d (`ENV[:PATH]` is a TypeError, not nil), and
/// then two things a C string cannot carry are refused rather than truncated.
/// `what` is CRuby's own word for the slot, `name` or `value`.
fn env_bytes(v: &RubyValue, what: &str) -> Result<OsString, Signal> {
    let s = convert::to_rstr(v)?;
    let g = s.lock();
    if !g.encoding().ascii_compatible() {
        return Err(arg_error!(
            "bad environment variable {what}: ASCII incompatible encoding: {}",
            g.encoding().name()
        ));
    }
    if g.bytes().contains(&0) {
        return Err(arg_error!(
            "bad environment variable {what}: contains null byte"
        ));
    }
    Ok(OsString::from_vec(g.bytes().to_vec()))
}

fn key(v: &RubyValue) -> Result<OsString, Signal> {
    env_bytes(v, "name")
}

/// A variable's text as Ruby sees it: FROZEN, tagged with the locale's
/// encoding, and transcoded to `Encoding.default_internal` when one is set.
/// Text the transcoder refuses keeps its bytes and the locale's tag.
fn env_str(s: &OsStr) -> RubyValue {
    let bytes = s.as_bytes().to_vec();
    let ext = crate::builtins::encoding::locale_encoding();
    let v = match crate::encoding::default_internal() {
        _ if ext == crate::encoding::ASCII_8BIT
            || (ext == crate::encoding::US_ASCII && !bytes.is_ascii()) =>
        {
            crate::string_from_bytes(bytes, crate::encoding::ASCII_8BIT)
        }
        Some(int) if int != ext && bytes.is_ascii() => crate::string_from_bytes(bytes, int),
        Some(int) if int != ext => {
            let opts = crate::encoding::TranscodeOptions::default();
            match crate::encoding::transcode(&bytes, ext, int, &opts, None) {
                Ok(out) => crate::string_from_bytes(out, int),
                Err(_) => crate::string_from_bytes(bytes, ext),
            }
        }
        _ => crate::string_from_bytes(bytes, ext),
    };
    v.set_frozen();
    RubyValue::Str(v)
}

/// `getenv(3)`. A name the C call could not even ask about -- empty, or
/// carrying `=` -- is simply not set, which is what it answers there.
fn get(k: &OsStr) -> Option<OsString> {
    std::env::var_os(k)
}

/// `setenv(3)`/`unsetenv(3)`, reporting the two names it refuses.
///
/// `std::env::set_var` PANICS on them, and a panic inside a built-in takes the
/// process with it, so they are caught first and raise what CRuby raises.
fn set(k: &OsStr, v: Option<&OsStr>) -> Result<(), Signal> {
    if k.is_empty() || k.as_bytes().contains(&b'=') {
        // An absent variable has nothing to remove, whatever its name.
        let call = match v {
            Some(_) => "setenv",
            None => return Ok(()),
        };
        return Err(crate::dispatch::raise_error(
            "Errno::EINVAL",
            format!("Invalid argument - {call}({})", k.to_string_lossy()),
        ));
    }
    // SAFETY: `set_var` is unsafe since Rust 2024 because it races with a
    // concurrent `getenv` in OTHER threads (a libc hazard, not a Rust one). A
    // Ruby program mutating ENV from several threads has the same hazard under
    // CRuby.
    unsafe {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
    Ok(())
}

/// `env_aset`: nil DELETES, and the value is converted before either word is
/// checked, so a `to_str` that raises leaves the environment alone.
fn assign(name: &RubyValue, value: &RubyValue) -> Result<(), Signal> {
    if value.is_nil() {
        return set(&key(name)?, None);
    }
    let name = RubyValue::Str(convert::to_rstr(name)?);
    let value = RubyValue::Str(convert::to_rstr(value)?);
    let k = key(&name)?;
    set(&k, Some(&env_bytes(&value, "value")?))
}

fn str_val(s: String) -> RubyValue {
    RubyValue::Str(crate::collections::string_new(s))
}

fn pair(k: &OsStr, v: &OsStr) -> RubyValue {
    RubyValue::Array(crate::array_new(vec![env_str(k), env_str(v)]))
}

/// Every pair currently set, in `environ` order -- the order CRuby walks, and
/// so the order `ENV.keys`, `ENV.each` and `ENV.shift` show.
fn pairs() -> Vec<(OsString, OsString)> {
    std::env::vars_os().collect()
}

/// How many variables are set, for the enumerators ENV's block methods answer.
pub(crate) fn size() -> i64 {
    std::env::vars_os().count() as i64
}

/// `ENV.select`/`filter`/`reject` -- a HASH of the pairs the block keeps
/// (`keep == false` inverts it). ENV has no copy of itself to answer with, so
/// CRuby's rows return a plain Hash too.
fn env_filter(p: &crate::RProc, keep: bool) -> Result<RubyValue, Signal> {
    let mut out = Vec::new();
    for (k, v) in pairs() {
        let (kv, vv) = (env_str(&k), env_str(&v));
        if p.call(&[kv.clone(), vv.clone()])?.truthy() == keep {
            out.push((kv, vv));
        }
    }
    Ok(RubyValue::Hash(crate::collections::hash_new(out)))
}

/// A fresh Hash snapshot of the current environment. ENV's read-only
/// Hash/Enumerable surface (`count`, `min`, `grep`, `lazy`, `tally`, ...)
/// dispatches through this snapshot -- see the ENV arm in
/// `dispatch::send_value_in` -- so those methods don't each need a
/// hand-written passthrough. Mutators keep their own entries below since they
/// must write the real environment, not a copy.
pub fn snapshot() -> RubyValue {
    RubyValue::Hash(crate::collections::hash_new(
        pairs()
            .iter()
            .map(|(k, v)| (env_str(k), env_str(v)))
            .collect(),
    ))
}

/// `rb_get_freeze_opt`'s checks on `clone`'s keywords.
fn clone_opts(opts: Option<&RubyValue>) -> Result<(), Signal> {
    let Some(RubyValue::Hash(h)) = opts else {
        return Ok(());
    };
    for (k, v) in crate::collections::hash_pairs(h) {
        match (&k, &v) {
            (RubyValue::Symbol(s), RubyValue::Nil | RubyValue::Bool(_))
                if s.name_str() == "freeze" => {}
            (RubyValue::Symbol(s), v) if s.name_str() == "freeze" => {
                return Err(arg_error!(
                    "unexpected value for freeze: {}",
                    crate::builtins::class_name_of(v)
                ));
            }
            (k, _) => return Err(arg_error!("unknown keyword: {}", k.inspect_string())),
        }
    }
    Ok(())
}

/// Whether a Hash-shaped argument IS ENV, which `update`/`replace` skip.
fn is_env(v: &RubyValue) -> bool {
    matches!(v, RubyValue::Object(o) if is_env_obj(o))
}

// ENV's method table. Because ENV is dispatched by IDENTITY (its class is
// `Object`, so a table keyed by a REAL ClassId would answer for every plain
// Object -- see the module docs and the `is_env` arm in `dispatch`), the
// header names the reserved `ENV_SINGLETON_CLASS` key rather than a class
// anything reports. Everything else is the ordinary DSL: `dispatch` calls the
// `lookup` this block generates, exactly as it called the hand-rolled one.
ruby_class! {
    Env = zeo_abi::ENV_SINGLETON_CLASS < zeo_abi::OBJECT_CLASS;

    def "[]"(_recv, name) {
        Ok(get(&key(name)?).map_or(RubyValue::Nil, |v| env_str(&v)))
    }
    def "[]=" | "store"(_recv, name, value) {
        assign(name, value)?;
        Ok(value.clone())
    }
    def "fetch" cfunc (_recv, name, default?, &block) {
        if block.is_some() && default.is_some() {
            crate::builtins::warning::rb_warn("block supersedes default value argument");
        }
        fetch(name, default, block.as_ref())
    }
    def "fetch_values"(_recv, *names, &block) {
        let out: Result<Vec<_>, Signal> =
            names.iter().map(|n| fetch(n, None, block.as_ref())).collect();
        Ok(RubyValue::Array(crate::array_new(out?)))
    }
    def "key?" | "has_key?" | "include?" | "member?"(_recv, name) {
        Ok(RubyValue::Bool(get(&key(name)?).is_some()))
    }
    // These would otherwise reach the Hash snapshot (which silently accepts a
    // non-String key); ENV validates the key to a String first, so a Symbol
    // raises TypeError -- matching CRuby.
    def "assoc"(_recv, name) {
        let k = key(name)?;
        Ok(get(&k).map_or(RubyValue::Nil, |v| pair(&k, &v)))
    }
    def "values_at"(_recv, *names) {
        let mut out = Vec::with_capacity(names.len());
        for a in names {
            out.push(get(&key(a)?).map_or(RubyValue::Nil, |v| env_str(&v)));
        }
        Ok(RubyValue::Array(crate::array_new(out)))
    }
    // The keys of the answer are the ARGUMENTS, not the names they convert to.
    def "slice"(_recv, *names) {
        let mut out = Vec::new();
        for a in names {
            if let Some(v) = get(&key(a)?) {
                out.push((a.clone(), env_str(&v)));
            }
        }
        Ok(RubyValue::Hash(crate::collections::hash_new(out)))
    }
    def "delete"(_recv, name, &block) {
        let k = key(name)?;
        match (get(&k), block) {
            (Some(v), _) => {
                set(&k, None)?;
                Ok(env_str(&v))
            }
            // A miss yields to the block if one was given, else nil.
            (None, Some(RubyValue::Proc(p))) => p.call(std::slice::from_ref(name)),
            (None, _) => Ok(RubyValue::Nil),
        }
    }
    def "key"(_recv, value) {
        let want = env_bytes(value, "value")?;
        Ok(pairs()
            .iter()
            .find(|(_, v)| *v == want)
            .map_or(RubyValue::Nil, |(k, _)| env_str(k)))
    }
    def "keys"(_recv) {
        Ok(RubyValue::Array(crate::collections::array_new(
            pairs().iter().map(|(k, _)| env_str(k)).collect(),
        )))
    }
    def "values"(_recv) {
        Ok(RubyValue::Array(crate::collections::array_new(
            pairs().iter().map(|(_, v)| env_str(v)).collect(),
        )))
    }
    // `to_h { |name, value| [k, v] }` maps the snapshot. The errors are
    // `rb_env_to_h`'s own, which carry no element index.
    def "to_h"(_recv, &block) {
        let all = snapshot();
        match block {
            Some(RubyValue::Proc(p)) => {
                let RubyValue::Hash(h) = &all else {
                    unreachable!("the snapshot is a Hash");
                };
                let mut out = Vec::new();
                for (k, v) in crate::collections::hash_pairs(h) {
                    let answer = p.call(&[k, v])?;
                    let Some(RubyValue::Array(pair)) =
                        crate::builtins::convert::check_to_ary(&answer)?
                    else {
                        return Err(type_error!(
                            "wrong element type {} (expected array)",
                            crate::builtins::class_name_of(&answer)
                        ));
                    };
                    match &pair.lock()[..] {
                        [k, v] => out.push((k.clone(), v.clone())),
                        other => {
                            return Err(arg_error!(
                                "element has wrong array length (expected 2, was {})",
                                other.len()
                            ));
                        }
                    }
                }
                Ok(RubyValue::Hash(crate::hash_new(out)))
            }
            _ => Ok(all),
        }
    }
    def "to_hash"(_recv) {
        Ok(snapshot())
    }
    def "size" | "length"(_recv) {
        Ok(RubyValue::Int(size()))
    }
    def "empty?"(_recv) {
        Ok(RubyValue::Bool(size() == 0))
    }
    // One [name, value] pair per yield, which a two-parameter block spreads.
    def "each" | "each_pair"(recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, &[], block);
        for (k, v) in pairs() {
            p.call(&[env_str(&k), env_str(&v)])?;
        }
        Ok(recv.clone())
    }
    def "each_key"(recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, &[], block);
        for (k, _) in pairs() {
            p.call(&[env_str(&k)])?;
        }
        Ok(recv.clone())
    }
    def "each_value"(recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, &[], block);
        for (_, v) in pairs() {
            p.call(&[env_str(&v)])?;
        }
        Ok(recv.clone())
    }
    // The non-destructive filters answer a HASH, not an ENV -- ENV has no
    // copy. Without these rows a receiverless-looking `ENV.select` reached
    // the private `Kernel#select` instead (`ENV` is an ordinary object, so
    // the MRO walk continues into Kernel).
    def "select" | "filter"(recv, &block) {
        env_filter(&crate::builtins::block_or_enum!(recv, &[], block), true)
    }
    def "reject"(recv, &block) {
        env_filter(&crate::builtins::block_or_enum!(recv, &[], block), false)
    }
    def "to_a"(_recv) {
        Ok(RubyValue::Array(crate::collections::array_new(
            pairs().iter().map(|(k, v)| pair(k, v)).collect(),
        )))
    }
    def "invert"(_recv) {
        Ok(RubyValue::Hash(crate::collections::hash_new(
            pairs().iter().map(|(k, v)| (env_str(v), env_str(k))).collect(),
        )))
    }
    // Both probe with `rb_check_string_type`: a value that is no String cannot
    // be in the environment, and the answer for one is nil -- not false.
    def "rassoc"(_recv, value) {
        let Some(want) = check_value(value)? else {
            return Ok(RubyValue::Nil);
        };
        Ok(pairs()
            .iter()
            .find(|(_, v)| *v == want)
            .map_or(RubyValue::Nil, |(k, v)| pair(k, v)))
    }
    def "has_value?" | "value?"(_recv, value) {
        Ok(match check_value(value)? {
            Some(want) => RubyValue::Bool(pairs().iter().any(|(_, v)| *v == want)),
            None => RubyValue::Nil,
        })
    }
    def "except"(_recv, *names) {
        let all = snapshot();
        crate::dispatch::send_value(&all, crate::Symbol::intern("except"), names, None)
    }
    // ENV has no hash table of its own to rebuild; CRuby's row answers nil.
    def "rehash"(_recv) {
        Ok(RubyValue::Nil)
    }
    def "clear"(recv) {
        for (k, _) in pairs() {
            set(&k, None)?;
        }
        Ok(recv.clone())
    }
    def "inspect"(_recv) {
        // `inspect` renders ENV like a Hash -- reuse the Hash inspect so the
        // shape can't drift from it.
        Ok(str_val(snapshot().inspect_string()))
    }
    // `ENV.to_s` is the literal `"ENV"` (NOT the Hash rendering `#inspect` gives).
    def "to_s"(_recv) {
        Ok(str_val("ENV".to_string()))
    }
    // ENV is a process-global singleton, so it can be neither copied nor frozen;
    // CRuby raises TypeError with these exact messages (overriding Kernel#dup/
    // #clone and #freeze, which is why they need explicit entries here rather
    // than falling through to the Hash snapshot).
    def "dup"(_recv) {
        Err(type_error!(
            "Cannot dup ENV, use ENV.to_h to get a copy of ENV as a hash"
        ))
    }
    // The options are read first, so a bad `freeze:` is an ArgumentError even
    // though no spelling of the call succeeds.
    def "clone" cfunc (_recv, **opts) {
        clone_opts(opts)?;
        Err(type_error!(
            "Cannot clone ENV, use ENV.to_h to get a copy of ENV as a hash"
        ))
    }
    def "freeze"(_recv) {
        Err(type_error!("cannot freeze ENV"))
    }
    // `ENV.update(hash, ...)` / `ENV.merge!(...)` -- set each name => value into
    // the real environment; a block resolves a key already present, taking
    // (key, old, new). Answers ENV.
    def "update" | "merge!"(recv, *hashes, &block) {
        for a in hashes {
            if is_env(a) {
                continue;
            }
            for (k, v) in crate::collections::hash_pairs(&convert::to_rhash(a)?) {
                let v = match (&block, get(&key(&k)?)) {
                    (Some(RubyValue::Proc(p)), Some(old)) => {
                        p.call(&[k.clone(), env_str(&old), v])?
                    }
                    _ => v,
                };
                assign(&k, &v)?;
            }
        }
        Ok(recv.clone())
    }
    // `ENV.delete_if { |k, v| }` -- remove every pair the block accepts; answers
    // ENV. `reject!` is the same removal but answers nil when NOTHING changed
    // (CRuby's bang-method convention).
    def "delete_if"(recv, &block) {
        remove_matching(&crate::builtins::block_or_enum!(recv, &[], block), true)?;
        Ok(recv.clone())
    }
    def "reject!"(recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, &[], block);
        Ok(if remove_matching(&p, true)? { recv.clone() } else { RubyValue::Nil })
    }
    // `ENV.keep_if { |k, v| }` -- remove every pair the block REJECTS; answers
    // ENV. `select!`/`filter!` answer nil when nothing changed.
    def "keep_if"(recv, &block) {
        remove_matching(&crate::builtins::block_or_enum!(recv, &[], block), false)?;
        Ok(recv.clone())
    }
    def "select!" | "filter!"(recv, &block) {
        let p = crate::builtins::block_or_enum!(recv, &[], block);
        Ok(if remove_matching(&p, false)? { recv.clone() } else { RubyValue::Nil })
    }
    // `ENV.shift` -- remove and return the first `[name, value]` pair, nil if
    // the environment is empty.
    def "shift"(_recv) {
        match pairs().first() {
            Some((k, v)) => {
                set(k, None)?;
                Ok(pair(k, v))
            }
            None => Ok(RubyValue::Nil),
        }
    }
    // `ENV.replace(hash)` -- make the environment exactly `hash`. The new pairs
    // go in first and the leftovers come out after, so a bad pair raises with
    // the rest of the environment still there.
    def "replace"(recv, hash) {
        if is_env(hash) {
            return Ok(recv.clone());
        }
        let mut stale: Vec<OsString> = pairs().into_iter().map(|(k, _)| k).collect();
        for (k, v) in crate::collections::hash_pairs(&convert::to_rhash(hash)?) {
            assign(&k, &v)?;
            let k = key(&k)?;
            stale.retain(|s| *s != k);
        }
        for k in stale {
            set(&k, None)?;
        }
        Ok(recv.clone())
    }
}

/// `ENV.fetch`'s body, which `fetch_values` runs once per name. The BLOCK
/// outranks a positional default.
fn fetch(
    name: &RubyValue,
    default: Option<&RubyValue>,
    block: Option<&RubyValue>,
) -> Result<RubyValue, Signal> {
    if let Some(v) = get(&key(name)?) {
        return Ok(env_str(&v));
    }
    if let Some(RubyValue::Proc(p)) = block {
        return p.call(std::slice::from_ref(name));
    }
    if let Some(d) = default {
        return Ok(d.clone());
    }
    Err(crate::dispatch::raise_error_details(
        "KeyError",
        format!("key not found: \"{}\"", name.try_display_string()?),
        &[("key", name.clone()), ("receiver", env_value())],
    ))
}

/// `rb_check_string_type` on a value being looked FOR: `None` when it is no
/// String at all.
fn check_value(v: &RubyValue) -> Result<Option<OsString>, Signal> {
    Ok(match convert::check_to_str(v)? {
        Some(RubyValue::Str(s)) => Some(OsString::from_vec(s.lock().bytes().to_vec())),
        _ => None,
    })
}

/// Remove every environment pair for which `block(key, value)`'s truth equals
/// `remove_when` (`true` for `delete_if`/`reject!`, `false` for `keep_if`/
/// `select!`). Returns whether anything was removed, which the bang variants
/// use to answer nil-on-no-change.
fn remove_matching(p: &crate::RProc, remove_when: bool) -> Result<bool, Signal> {
    let mut changed = false;
    for (k, v) in pairs() {
        if p.call(&[env_str(&k), env_str(&v)])?.truthy() == remove_when {
            set(&k, None)?;
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Symbol;
    use crate::test_support::str_value;

    /// Each test uses its own variable name: `std::env` is process-global and
    /// Rust runs tests in threads, so a shared name would race.
    fn with_var<T>(name: &str, value: &str, f: impl FnOnce() -> T) -> T {
        unsafe { std::env::set_var(name, value) };
        let out = f();
        unsafe { std::env::remove_var(name) };
        out
    }

    /// The rows are `ruby_class!`-generated, so their Rust fn names are
    /// mangled; the tests reach them the way dispatch does, through `lookup`.
    fn m(name: &str) -> crate::builtins::BuiltinMethodFn {
        lookup(name).unwrap_or_else(|| panic!("ENV.{name} is defined"))
    }

    /// `ENV.class` is Object, not Hash -- oracle-verified. A Hash model would
    /// get this wrong and snapshot the environment besides.
    #[test]
    fn env_is_an_object_not_a_hash() {
        let e = env_value();
        assert_eq!(e.class_id(), OBJECT_CLASS);
        let RubyValue::Object(o) = &e else {
            panic!("ENV must be an Object");
        };
        assert!(is_env_obj(o));
        let other: crate::dispatch::RObj = std::sync::Arc::new(crate::dispatch::Object::default());
        assert!(!is_env_obj(&other));
    }

    #[test]
    fn get_reads_the_live_environment() {
        with_var("ZEO_TEST_GET", "yes", || {
            let got = m("[]")(&env_value(), &[str_value("ZEO_TEST_GET")], None).unwrap();
            assert_eq!(got.to_display_string(), "yes");
        });
        // Absent after the scope: reads are live, not a startup snapshot.
        let got = m("[]")(&env_value(), &[str_value("ZEO_TEST_GET")], None).unwrap();
        assert!(matches!(got, RubyValue::Nil));
    }

    #[test]
    fn set_then_get_round_trips_and_nil_deletes() {
        let e = env_value();
        m("[]=")(&e, &[str_value("ZEO_TEST_SET"), str_value("v1")], None).unwrap();
        assert_eq!(
            m("[]")(&e, &[str_value("ZEO_TEST_SET")], None)
                .unwrap()
                .to_display_string(),
            "v1"
        );
        // `ENV["X"] = nil` deletes.
        m("[]=")(&e, &[str_value("ZEO_TEST_SET"), RubyValue::Nil], None).unwrap();
        assert!(matches!(
            m("[]")(&e, &[str_value("ZEO_TEST_SET")], None).unwrap(),
            RubyValue::Nil
        ));
    }

    #[test]
    fn fetch_falls_back_to_a_default_then_a_block() {
        let e = env_value();
        let d = m("fetch")(
            &e,
            &[str_value("ZEO_TEST_MISSING"), str_value("dflt")],
            None,
        )
        .unwrap();
        assert_eq!(d.to_display_string(), "dflt");

        let blk = RubyValue::Proc(crate::RProc::new(|args: &[RubyValue]| {
            Ok(RubyValue::Str(crate::collections::string_new(format!(
                "computed:{}",
                args[0].to_display_string()
            ))))
        }));
        let b = m("fetch")(&e, &[str_value("ZEO_TEST_MISSING")], Some(blk)).unwrap();
        assert_eq!(b.to_display_string(), "computed:ZEO_TEST_MISSING");
    }

    /// A bare `fetch` miss raises KeyError (registry-less: a panic).
    #[test]
    fn fetch_raises_key_error_with_no_default() {
        let r = std::panic::catch_unwind(|| {
            m("fetch")(&env_value(), &[str_value("ZEO_TEST_ABSENT")], None)
        });
        assert!(r.is_err());
    }

    #[test]
    fn key_p_and_delete() {
        let e = env_value();
        m("[]=")(&e, &[str_value("ZEO_TEST_DEL"), str_value("x")], None).unwrap();
        assert!(matches!(
            m("key?")(&e, &[str_value("ZEO_TEST_DEL")], None).unwrap(),
            RubyValue::Bool(true)
        ));
        let old = m("delete")(&e, &[str_value("ZEO_TEST_DEL")], None).unwrap();
        assert_eq!(old.to_display_string(), "x");
        assert!(matches!(
            m("key?")(&e, &[str_value("ZEO_TEST_DEL")], None).unwrap(),
            RubyValue::Bool(false)
        ));
        // Deleting an absent key is nil, not an error.
        assert!(matches!(
            m("delete")(&e, &[str_value("ZEO_TEST_DEL")], None).unwrap(),
            RubyValue::Nil
        ));
    }

    /// A non-String key is a TypeError, not a silent nil.
    #[test]
    fn a_non_string_key_raises_type_error() {
        let r = std::panic::catch_unwind(|| {
            m("[]")(
                &env_value(),
                &[RubyValue::Symbol(Symbol::intern("PATH"))],
                None,
            )
        });
        assert!(r.is_err());
    }

    #[test]
    fn to_h_and_keys_see_a_set_variable() {
        with_var("ZEO_TEST_TOH", "1", || {
            let e = env_value();
            let RubyValue::Hash(h) = m("to_h")(&e, &[], None).unwrap() else {
                panic!("expected a Hash")
            };
            assert!(!h.lock().is_empty());

            let RubyValue::Array(ks) = m("keys")(&e, &[], None).unwrap() else {
                panic!("expected an Array")
            };
            let names: Vec<String> = ks.lock().iter().map(|k| k.to_display_string()).collect();
            assert!(names.contains(&"ZEO_TEST_TOH".to_string()));
        });
    }

    #[test]
    fn each_yields_every_pair() {
        with_var("ZEO_TEST_EACH", "v", || {
            let seen = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
            let sink = seen.clone();
            let blk = RubyValue::Proc(crate::RProc::new(move |args: &[RubyValue]| {
                sink.lock().push(args[0].to_display_string());
                Ok(RubyValue::Nil)
            }));
            m("each")(&env_value(), &[], Some(blk)).unwrap();
            assert!(seen.lock().contains(&"ZEO_TEST_EACH".to_string()));
        });
    }

    #[test]
    fn lookup_finds_the_env_names() {
        assert!(lookup("[]").is_some());
        assert!(lookup("fetch").is_some());
        assert!(lookup("to_h").is_some());
        assert!(lookup("nope").is_none());
    }
}
