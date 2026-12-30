//! `json` (CRuby's bundled `json` gem). `require "json"` activates the `JSON`
//! module.
//!
//! Both halves are zeo's own: [`parser`] is a recursive descent straight into
//! `RubyValue` and [`generator`] carries the option state. serde_json cannot
//! express what the gem does -- comments, a trailing comma, `NaN`, `-0` as
//! an Integer, an integer past `u64`, `max_nesting`, an `on_load:` hook -- and it has no event layer low enough to fix that from.
//! Owning the parse also means owning CRuby's own error texts.
//!
//! Semantics probed against ruby 4.1.0 (json 3.3.2): objects -> `Hash` with
//! String keys (Symbols with `symbolize_names: true`), arrays -> `Array`,
//! `null` -> `nil`, an integer literal -> `Integer` exactly however long, a
//! real -> `Float` (or `decimal_class:`).
//!
//! The exception classes live in this gem's RUBY half
//! (`ext/json/lib/json.rb`), as does the whole public surface: a feature-gated NATIVE class cannot register a
//! constructible exception, so `JSONError`, `ParserError`, `NestingError`
//! and `GeneratorError` are Ruby there and raised by name from here.

mod generator;
mod parser;

use crate::{RubyValue, Signal, string_new};
use zeo_macros::ruby_module;

/// `freeze: true` for one container; its contents were frozen as they were
/// finished.
fn freeze_container(v: &RubyValue) {
    match v {
        RubyValue::Array(a) => a.set_frozen(),
        RubyValue::Hash(h) => h.set_frozen(),
        _ => {}
    }
}

/// The options Hash as name/value pairs. `nil` and nothing at all are both no
/// options.
fn option_pairs(opts: &RubyValue) -> Result<Vec<(RubyValue, RubyValue)>, Signal> {
    match opts {
        RubyValue::Nil => Ok(Vec::new()),
        RubyValue::Hash(h) => Ok(crate::hash_pairs(h)),
        other => Err(crate::builtins::type_error!(
            "wrong argument type {} (expected Hash)",
            crate::builtins::class_name_of(other)
        )),
    }
}

/// The option an entry names, or `None` for a key that is not a Symbol.
fn option_name(key: &RubyValue) -> Option<String> {
    match key {
        RubyValue::Symbol(s) => Some(s.name().to_string()),
        _ => None,
    }
}

fn unknown_keywords(unknown: &[String]) -> Result<(), Signal> {
    match unknown {
        [] => Ok(()),
        [one] => Err(crate::builtins::arg_error!("unknown keyword: {one}")),
        many => Err(crate::builtins::arg_error!(
            "unknown keywords: {}",
            many.join(", ")
        )),
    }
}

/// `max_nesting:` and `depth:` -- false or nil is zero, a negative is refused.
fn size_opt(v: &RubyValue, name: &str) -> Result<i64, Signal> {
    if !v.truthy() {
        return Ok(0);
    }
    let n = crate::builtins::convert::to_index(v)?;
    match n < 0 {
        true => Err(crate::builtins::arg_error!("{name} must be >= 0 (got {n})")),
        false => Ok(n),
    }
}

/// `max_nesting:` as the limit it sets, zero being none.
fn nesting_opt(v: &RubyValue) -> Result<Option<i64>, Signal> {
    Ok(Some(size_opt(v, "max_nesting")?).filter(|n| *n != 0))
}

/// A value that has to be a Proc, or convert to one.
fn proc_opt(v: &RubyValue, name: &str) -> Result<RubyValue, Signal> {
    if matches!(v, RubyValue::Proc(_)) {
        return Ok(v.clone());
    }
    let to_proc = crate::Symbol::intern("to_proc");
    if crate::dispatch::responds_to(v.class_id(), to_proc, true) {
        let made = crate::dispatch::send_value(v, to_proc, &[], None)?;
        if matches!(made, RubyValue::Proc(_)) {
            return Ok(made);
        }
    }
    Err(crate::builtins::type_error!("{name} must be a Proc"))
}

fn parse_opts(opts: &RubyValue) -> Result<parser::Opts, Signal> {
    let mut o = parser::Opts::default();
    let mut unknown = Vec::new();
    for (key, v) in option_pairs(opts)? {
        let on = v.truthy();
        match option_name(&key).as_deref() {
            Some("max_nesting") => o.max_nesting = nesting_opt(&v)?,
            Some("allow_nan") => o.allow_nan = on,
            Some("allow_trailing_comma") => o.allow_trailing_comma = on,
            Some("allow_comments") => o.allow_comments = on,
            Some("allow_control_characters") => o.allow_control_characters = on,
            Some("allow_invalid_escape") => o.allow_invalid_escape = on,
            Some("allow_duplicate_key") => o.allow_duplicate_key = on,
            Some("symbolize_names") => o.symbolize = on,
            Some("freeze") => o.freeze = on,
            Some("on_load") => {
                o.on_load = on.then(|| proc_opt(&v, "on_load")).transpose()?;
            }
            Some("decimal_class") => o.decimal_class = on.then(|| v.clone()),
            _ => unknown.push(key.to_display_string()),
        }
    }
    unknown_keywords(&unknown)?;
    Ok(o)
}

/// A layout option: a String, or nothing.
fn text_opt(v: &RubyValue) -> Result<String, Signal> {
    match v {
        v if !v.truthy() => Ok(String::new()),
        RubyValue::Str(s) => Ok(s.lock().to_utf8_lossy().into_owned()),
        other => Err(crate::builtins::type_error!(
            "wrong argument type {} (expected String)",
            crate::builtins::class_name_of(other)
        )),
    }
}

fn gen_state(opts: &RubyValue) -> Result<generator::State, Signal> {
    let mut st = generator::State::default();
    let mut unknown = Vec::new();
    for (key, v) in option_pairs(opts)? {
        let on = v.truthy();
        match option_name(&key).as_deref() {
            Some("indent") => st.indent = text_opt(&v)?,
            Some("space") => st.space = text_opt(&v)?,
            Some("space_before") => st.space_before = text_opt(&v)?,
            Some("object_nl") => st.object_nl = text_opt(&v)?,
            Some("array_nl") => st.array_nl = text_opt(&v)?,
            Some("max_nesting") => st.max_nesting = nesting_opt(&v)?,
            Some("allow_nan") => st.allow_nan = on,
            Some("ascii_only") => st.ascii_only = on,
            Some("depth") => st.depth = size_opt(&v, "depth")?,
            Some("buffer_initial_length") => {}
            Some("script_safe") => st.script_safe = on,
            Some("strict") => st.strict = on,
            Some("allow_duplicate_key") => st.allow_duplicate_key = on,
            Some("rfc8785") => st.rfc8785 = on,
            Some("as_json") => {
                st.as_json = on.then(|| proc_opt(&v, "as_json")).transpose()?;
            }
            Some("sort_keys") => {
                st.sort_keys = match &v {
                    RubyValue::Proc(_) => Some(v.clone()),
                    RubyValue::Bool(true) => Some(generator::default_sort()?),
                    v if !v.truthy() => None,
                    _ => {
                        return Err(crate::builtins::type_error!(
                            "The `sort_keys` argument must be a boolean or a Proc"
                        ));
                    }
                };
            }
            _ => unknown.push(key.to_display_string()),
        }
    }
    unknown_keywords(&unknown)?;
    st.check_rfc8785()?;
    Ok(st)
}

/// The document's bytes. A binary String is read as UTF-8, and any other
/// encoding is transcoded to it.
fn parse_text(v: &RubyValue) -> Result<Vec<u8>, Signal> {
    let text = crate::builtins::convert::to_rstr(v)?;
    {
        let g = text.lock();
        let enc = g.encoding();
        if enc == crate::encoding::UTF_8 || enc == crate::encoding::ASCII_8BIT {
            return Ok(g.bytes().to_vec());
        }
    }
    let converted = generator::encode_utf8(&RubyValue::Str(text))?;
    Ok(crate::builtins::convert::to_rstr(&converted)?.lock().bytes().to_vec())
}

ruby_module! {
    JSON = zeo_abi::JSON_MODULE;

    // The two halves the Ruby file builds everything else out of. They are
    // private, so a program listing what `JSON` answers does not see them.
    //
    // `__parse(source, options)`; the options are checked first, as they are
    // where the gem builds its config before it looks at the source.
    private def self."__parse" (_recv, source, options) {
        let opts = parse_opts(options)?;
        let bytes = parse_text(source)?;
        parser::Parser::new(&bytes, &opts).parse_document()
    }
    // `__parse_options(options)` raises what `__parse` would for them.
    private def self."__parse_options" (_recv, options) {
        parse_opts(options)?;
        Ok(RubyValue::Nil)
    }
    // `__generate(obj, options, fallback)`. Without `fallback` the outermost
    // value is written by its core type even when its class is a subclass,
    // which is how `to_json` on one does not call itself.
    private def self."__generate" (_recv, obj, options, fallback) {
        let mut st = gen_state(options)?;
        let mut out = String::new();
        generator::generate_into(obj, &mut st, fallback.truthy(), &mut out)?;
        Ok(RubyValue::Str(string_new(out)))
    }
    private def self."__generate_options" (_recv, options) {
        gen_state(options)?;
        Ok(RubyValue::Nil)
    }

    // A `require` whose name is computed activates this half alone, because no
    // Ruby source is carried for it. These two answer then; `json.rb` replaces
    // them whenever it is compiled in.
    module_function def "parse" (_recv, source, options?) {
        let opts = parse_opts(options.unwrap_or(&RubyValue::Nil))?;
        let bytes = parse_text(source)?;
        parser::Parser::new(&bytes, &opts).parse_document()
    }
    module_function def "generate" (_recv, obj, options?) {
        let mut st = gen_state(options.unwrap_or(&RubyValue::Nil))?;
        let mut out = String::new();
        generator::generate_into(obj, &mut st, true, &mut out)?;
        Ok(RubyValue::Str(string_new(out)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{array_new, hash_new};

    fn s(text: &str) -> RubyValue {
        RubyValue::Str(string_new(text.to_string()))
    }
    fn t(v: Result<RubyValue, Signal>) -> String {
        match v.unwrap() {
            RubyValue::Str(s) => s.lock().to_utf8_lossy().into_owned(),
            other => panic!("expected Str, got {other:?}"),
        }
    }
    /// `JSON`'s `ruby_module!`-generated functions have mangled Rust idents, so
    /// the tests call them the way real dispatch does -- through the registered
    /// module-function `lookup`.
    fn f(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(zeo_abi::JSON_MODULE)
            .expect("JSON is a registered builtin table")
            .class
            .as_ref()
            .expect("JSON has module functions");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("JSON.{name} is defined"))
    }

    fn opts(pairs: &[(&str, &str)]) -> RubyValue {
        RubyValue::Hash(hash_new(
            pairs
                .iter()
                .map(|(k, v)| (RubyValue::Symbol(crate::Symbol::intern(k)), s(v)))
                .collect(),
        ))
    }
    fn generate(v: RubyValue, options: RubyValue) -> String {
        let args = [v, options, RubyValue::Bool(true)];
        t(f("__generate")(&RubyValue::Nil, &args, None))
    }
    fn parse(text: &str) -> RubyValue {
        f("__parse")(&RubyValue::Nil, &[s(text), RubyValue::Nil], None).unwrap()
    }

    #[test]
    fn generate_matches_ruby() {
        let inner = RubyValue::Array(array_new(vec![
            RubyValue::Int(2),
            RubyValue::Float(3.5),
            RubyValue::Nil,
            RubyValue::Bool(true),
        ]));
        let h = RubyValue::Hash(hash_new(vec![(s("a"), RubyValue::Int(1)), (s("b"), inner)]));
        assert_eq!(
            generate(h, RubyValue::Nil),
            "{\"a\":1,\"b\":[2,3.5,null,true]}"
        );
    }

    #[test]
    fn a_pretty_layout_matches_ruby() {
        let h = RubyValue::Hash(hash_new(vec![
            (s("a"), RubyValue::Int(1)),
            (
                s("b"),
                RubyValue::Array(array_new(vec![RubyValue::Int(2), RubyValue::Int(3)])),
            ),
        ]));
        let layout = opts(&[
            ("indent", "  "),
            ("space", " "),
            ("object_nl", "\n"),
            ("array_nl", "\n"),
        ]);
        assert_eq!(
            generate(h, layout),
            "{\n  \"a\": 1,\n  \"b\": [\n    2,\n    3\n  ]\n}"
        );
    }

    #[test]
    fn parse_roundtrips_types() {
        let v = parse(r#"{"a":1,"b":[2,3.5,null,true],"c":"x"}"#);
        let RubyValue::Hash(h) = &v else {
            panic!("expected Hash")
        };
        assert!(matches!(
            crate::collections::hash_get(h, &s("a")),
            RubyValue::Int(1)
        ));
        assert!(matches!(parse("42"), RubyValue::Int(42)));
        assert!(matches!(parse("3.14"), RubyValue::Float(_)));
    }
}
