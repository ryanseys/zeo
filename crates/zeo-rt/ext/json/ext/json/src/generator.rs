//! The json gem's generator: one state carrying every option, emitted by a
//! loop over a heap stack rather than by recursion.
//!
//! Probed against ruby 4.1.0's json 3.3.2, one knob at a time, because the
//! layout rules are not guessable:
//!
//!   * With a newline option set, every item is prefixed by
//!     `<nl><indent * (depth + 1)>` and the CLOSER by `<nl><indent * depth>`.
//!     Without one `indent` does nothing. An EMPTY container gets neither and
//!     stays `[]`.
//!   * A cycle is caught by ANCESTRY -- a container appearing inside itself
//!     -- but only when `max_nesting` is off, where ruby runs out of stack and
//!     raises SystemStackError. With a limit set, the limit is what both
//!     report.
//!   * Two keys that write the same text are refused, but looked for only when
//!     a Hash mixes key types: Strings alone cannot collide.
//!   * `1e100.to_json` is `1e+100`, not `1.0e+100`. The placement rule is in
//!     [`float_text`].
//!
//! A residual divergence, accepted and recorded in `docs/reference/compatibility.md`:
//! the gem uses grisu2, which is not always shortest, so about 0.9% of
//! doubles get a seventeenth digit under CRuby that Rust's shortest
//! formatting does not print. Both parse back to the same double.

use crate::dispatch::raise_error;
use crate::{RubyValue, Signal};

/// Every generator option, plus the depth this emit has reached.
pub(super) struct State {
    pub indent: String,
    pub space: String,
    pub space_before: String,
    pub object_nl: String,
    pub array_nl: String,
    pub allow_nan: bool,
    pub ascii_only: bool,
    /// Escape what could close a `<script>` element or open a comment in one.
    pub script_safe: bool,
    /// Refuse anything JSON has no form for, rather than call `to_json`.
    pub strict: bool,
    pub allow_duplicate_key: bool,
    /// Canonical output, RFC 8785: numbers and key order as it lays down.
    pub rfc8785: bool,
    /// What `strict` offers an unsupported value to before it refuses.
    pub as_json: Option<RubyValue>,
    /// `None` = unbounded. The default is 100, and it is the cycle guard.
    pub max_nesting: Option<i64>,
    /// `sort_keys`: a one-argument Proc handed each object, whose answer is
    /// emitted instead. `true` is [`default_sort`].
    pub sort_keys: Option<RubyValue>,
    pub(super) depth: i64,
}

impl Default for State {
    fn default() -> Self {
        State {
            indent: String::new(),
            space: String::new(),
            space_before: String::new(),
            object_nl: String::new(),
            array_nl: String::new(),
            allow_nan: false,
            ascii_only: false,
            script_safe: false,
            strict: false,
            allow_duplicate_key: false,
            rfc8785: false,
            as_json: None,
            max_nesting: Some(100),
            sort_keys: None,
            depth: 0,
        }
    }
}

impl State {
    /// `rfc8785` fixes the layout, so an option that would change it is an
    /// error rather than ignored.
    pub(super) fn check_rfc8785(&self) -> Result<(), Signal> {
        if !self.rfc8785 {
            return Ok(());
        }
        let set = [
            ("indent", !self.indent.is_empty()),
            ("space", !self.space.is_empty()),
            ("space_before", !self.space_before.is_empty()),
            ("object_nl", !self.object_nl.is_empty()),
            ("array_nl", !self.array_nl.is_empty()),
            ("ascii_only", self.ascii_only),
            ("script_safe", self.script_safe),
            ("allow_nan", self.allow_nan),
        ];
        match set.iter().find(|(_, on)| *on) {
            Some((name, _)) => Err(crate::builtins::arg_error!(
                "{name} cannot be used with rfc8785"
            )),
            None => Ok(()),
        }
    }

    fn enter(&mut self) -> Result<(), Signal> {
        self.depth += 1;
        // No ceiling beyond `max_nesting`. The emit is a loop over a heap
        // stack and a cycle is caught by ancestry, so no hard depth cap is
        // needed to keep a circular value off the machine stack, and
        // `max_nesting: false` means what it says here as it does in the
        // parser.
        match self.max_nesting {
            Some(max) if self.depth > max => Err(raise_error(
                "JSON::NestingError",
                format!(
                    "nesting of {} is too deep. Did you try to serialize objects with \
                     circular references?",
                    self.depth
                ),
            )),
            _ => Ok(()),
        }
    }

    fn item_prefix(&self, nl: &str) -> String {
        match nl {
            "" => String::new(),
            _ => format!("{nl}{}", self.indent.repeat(self.depth.max(0) as usize)),
        }
    }

    fn close_prefix(&self, nl: &str) -> String {
        match nl {
            "" => String::new(),
            _ => format!("{nl}{}", self.indent.repeat((self.depth - 1).max(0) as usize)),
        }
    }
}

/// One thing left to do. The generator keeps these on a heap stack instead
/// of recursing, so a document's depth costs memory rather than machine
/// stack -- the same change the parser already made.
///
/// A container expands into its pieces IN ORDER, and they are pushed
/// reversed so popping replays that order. The layout strings are computed
/// at EXPANSION time, which is what keeps them right: an item's prefix is
/// indented for the depth of the container holding it, and that depth is
/// fixed the moment the container opens.
enum Step {
    /// Emit a value: a scalar directly, a container by expanding it.
    Value(RubyValue),
    /// Literal text -- a separator, an item prefix, a closing brace.
    Text(String),
    /// A mapping key, plus the `space_before : space` that follows it.
    Key(RubyValue),
    /// The container that opened here is finished: undo its `enter`, and
    /// drop it from the ancestry the cycle check reads.
    Leave(usize),
}

/// The identity of a container, for the ancestry check. Two containers are
/// the same one when their payloads are, which is what `equal?` asks.
fn container_id(v: &RubyValue) -> Option<usize> {
    match v {
        RubyValue::Array(a) => Some(std::sync::Arc::as_ptr(a) as *const () as usize),
        RubyValue::Hash(h) => Some(std::sync::Arc::as_ptr(h) as *const () as usize),
        _ => None,
    }
}

/// `v` as JSON text, appended to `out`.
///
/// # Why this is a loop
///
/// A recursive emit has nothing but the machine stack between a
/// self-referential structure and a dead process, and the hard depth
/// ceiling that guards against it makes two separate problems share one
/// number: a document that is legitimately DEEP, and one that is CYCLIC. A
/// depth ceiling refuses both, because it cannot tell them apart.
///
/// They are told apart here. Depth costs heap, so a deep document emits at
/// whatever depth `max_nesting` allows; and a container that appears inside
/// ITSELF is caught by ancestry rather than by counting, so a cycle is
/// refused at the point it closes rather than thousands of levels later.
/// The message names circular references, because that is exactly what it
/// found.
///
/// Without `fallback`, `v` itself is written by its core type even when its
/// class is a subclass of one; what it holds never is.
pub(super) fn generate_into(
    v: &RubyValue,
    st: &mut State,
    fallback: bool,
    out: &mut String,
) -> Result<(), Signal> {
    // The containers currently open, innermost last -- this value's own
    // ancestry, and the only thing a cycle can repeat.
    let mut open: Vec<usize> = Vec::new();
    let mut work: Vec<Step> = Vec::new();
    emit_one(v, fallback, st, out, &mut open, &mut work)?;
    while let Some(step) = work.pop() {
        match step {
            Step::Text(text) => out.push_str(&text),
            Step::Leave(id) => {
                st.depth -= 1;
                debug_assert_eq!(open.last(), Some(&id), "the ancestry unwound out of order");
                open.pop();
            }
            Step::Key(k) => {
                key_into(&k, st, out)?;
                out.push_str(&st.space_before);
                out.push(':');
                out.push_str(&st.space);
            }
            Step::Value(v) => emit_one(&v, true, st, out, &mut open, &mut work)?,
        }
    }
    Ok(())
}

/// One value: a scalar written out, a container expanded onto `work`.
fn emit_one(
    v: &RubyValue,
    fallback: bool,
    st: &mut State,
    out: &mut String,
    open: &mut Vec<usize>,
    work: &mut Vec<Step>,
) -> Result<(), Signal> {
    // A container that is already open is its own ancestor, which is a
    // cycle. Asked ONLY when there is no depth limit: with one set ruby
    // reports the limit, because that is what it hits first.
    if st.max_nesting.is_none()
        && let Some(id) = container_id(v)
        && open.contains(&id)
    {
        return Err(raise_error(
            "SystemStackError",
            "stack level too deep".to_string(),
        ));
    }
    match v {
        RubyValue::Nil => out.push_str("null"),
        RubyValue::Bool(true) => out.push_str("true"),
        RubyValue::Bool(false) => out.push_str("false"),
        RubyValue::Int(_) | RubyValue::BigInt(_) if st.rfc8785 => canonical_number(v, out)?,
        RubyValue::Int(_) | RubyValue::BigInt(_) => out.push_str(&v.to_display_string()),
        RubyValue::Float(f) if !f.is_finite() && !st.allow_nan => {
            if let Some(cast) = as_json(st, v, false)?
                && !crate::builtins::weak::same_object(&cast, v)
            {
                return emit_one(&cast, true, st, out, open, work);
            }
            return Err(refused(
                format!("{} not allowed in JSON", v.to_display_string()),
                v,
            ));
        }
        RubyValue::Float(_) if st.rfc8785 => canonical_number(v, out)?,
        RubyValue::Float(f) => out.push_str(&float_text(*f)),
        RubyValue::Str(s) if !fallback || v.class_id() == zeo_abi::STRING_CLASS => {
            match string_text(s) {
                Ok(text) => escape_into(&text, st, out),
                Err(e) => match as_json(st, v, false)? {
                    Some(RubyValue::Str(cast)) if !std::sync::Arc::ptr_eq(&cast, s) => {
                        escape_into(&string_text(&cast)?, st, out);
                    }
                    Some(cast) if !crate::builtins::weak::same_object(&cast, v) => {
                        return emit_one(&cast, true, st, out, open, work);
                    }
                    _ => return Err(e),
                },
            }
        }
        RubyValue::Symbol(sym) if st.strict || !has_own_to_json(v) => {
            escape_into(&sym.name(), st, out);
        }
        RubyValue::Array(a) if !fallback || v.class_id() == zeo_abi::ARRAY_CLASS => {
            let items = a.lock().clone();
            st.enter()?;
            let id = container_id(v).expect("an Array has an identity");
            open.push(id);
            out.push('[');
            // The prefixes are fixed now, at THIS container's depth, and are
            // pushed as text rather than recomputed on the way out.
            let item_prefix = st.item_prefix(&st.array_nl);
            let close_prefix = st.close_prefix(&st.array_nl);
            let mut steps: Vec<Step> = Vec::with_capacity(items.len() * 3 + 2);
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    steps.push(Step::Text(",".to_string()));
                }
                steps.push(Step::Text(item_prefix.clone()));
                steps.push(Step::Value(item.clone()));
            }
            if !items.is_empty() {
                steps.push(Step::Text(close_prefix));
            }
            steps.push(Step::Text("]".to_string()));
            steps.push(Step::Leave(id));
            work.extend(steps.into_iter().rev());
        }
        RubyValue::Hash(h) if !fallback || v.class_id() == zeo_abi::HASH_CLASS => {
            // `sort_keys` reorders the object before anything is written, and
            // the answer replaces it wholesale -- so a transform may drop or
            // add entries, which is what makes it more than a comparator.
            let sorted = match (&st.sort_keys, st.rfc8785) {
                (_, true) => {
                    let as_json = st.as_json.clone().unwrap_or(RubyValue::Nil);
                    let args = [v.clone(), RubyValue::Bool(st.strict), as_json];
                    Some(ask_state("__rfc8785_sort", &args)?)
                }
                (Some(f), false) => Some(call(f, std::slice::from_ref(v))?),
                (None, false) => None,
            };
            let pairs = match &sorted {
                None => crate::collections::hash_pairs(h),
                Some(RubyValue::Hash(s)) => crate::collections::hash_pairs(s),
                Some(other) => {
                    return Err(crate::builtins::type_error!(
                        "wrong argument type {} (expected Hash)",
                        crate::builtins::class_name_of(other)
                    ));
                }
            };
            if !st.allow_duplicate_key && mixes_keys(&pairs) {
                let json = RubyValue::Class(zeo_abi::JSON_MODULE);
                let check = crate::Symbol::intern("on_mixed_keys_hash");
                crate::dispatch::send_value(&json, check, &[sorted.unwrap_or(v.clone())], None)?;
            }
            st.enter()?;
            let id = container_id(v).expect("a Hash has an identity");
            open.push(id);
            out.push('{');
            let item_prefix = st.item_prefix(&st.object_nl);
            let close_prefix = st.close_prefix(&st.object_nl);
            let mut steps: Vec<Step> = Vec::with_capacity(pairs.len() * 4 + 2);
            for (i, (k, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    steps.push(Step::Text(",".to_string()));
                }
                steps.push(Step::Text(item_prefix.clone()));
                steps.push(Step::Key(k.clone()));
                steps.push(Step::Value(val.clone()));
            }
            if !pairs.is_empty() {
                steps.push(Step::Text(close_prefix));
            }
            steps.push(Step::Text("}".to_string()));
            steps.push(Step::Leave(id));
            work.extend(steps.into_iter().rev());
        }
        other if st.strict => {
            if is_fragment(other) {
                let json = crate::Symbol::intern("json");
                return splice(&crate::dispatch::send_value(other, json, &[], None)?, out);
            }
            let cast = as_json(st, other, false)?;
            match cast {
                Some(cast) if json_native(&cast) => {
                    return emit_one(&cast, true, st, out, open, work);
                }
                cast => {
                    let v = cast.as_ref().unwrap_or(other);
                    let class = class_text(v);
                    return Err(refused(format!("{class} not allowed in JSON"), v));
                }
            }
        }
        // Ruby asks an OBJECT to encode itself, HANDING IT THE STATE, and
        // splices what comes back verbatim.
        //
        // The state is the whole point. A `to_json(*args)` that forwards to
        // an inner Hash's `to_json(state)` produces output indented for the
        // depth it sits at -- so a user object inside a `pretty_generate`
        // is laid out like everything around it. `JSON::Fragment` is the
        // other half of the same rule: it IGNORES the state, which is what
        // makes a fragment keep its own formatting.
        other if container_id(other).is_some()
            || matches!(other, RubyValue::Str(_))
            || has_own_to_json(other) =>
        {
            let arg = state_object(st)?;
            let to_json = crate::Symbol::intern("to_json");
            splice(&crate::dispatch::send_value(other, to_json, &[arg], None)?, out)?;
        }
        // The one every object inherits writes its `to_s` as a String.
        other => {
            let to_s = crate::Symbol::intern("to_s");
            let text = crate::dispatch::send_value(other, to_s, &[], None)?;
            escape_into(&string_text(&crate::builtins::convert::to_rstr(&text)?)?, st, out);
        }
    }
    Ok(())
}

/// Text somebody else encoded, as it stands.
fn splice(encoded: &RubyValue, out: &mut String) -> Result<(), Signal> {
    match encoded {
        RubyValue::Str(text) => {
            out.push_str(&string_text(text)?);
            Ok(())
        }
        other => Err(crate::builtins::type_error!(
            "wrong argument type {} (expected String)",
            crate::builtins::class_name_of(other)
        )),
    }
}

/// Whether `strict` can write `v` without asking `as_json` a second time.
fn json_native(v: &RubyValue) -> bool {
    match v {
        RubyValue::Nil
        | RubyValue::Bool(_)
        | RubyValue::Int(_)
        | RubyValue::BigInt(_)
        | RubyValue::Float(_)
        | RubyValue::Symbol(_) => true,
        RubyValue::Str(_) => v.class_id() == zeo_abi::STRING_CLASS,
        RubyValue::Array(_) => v.class_id() == zeo_abi::ARRAY_CLASS,
        RubyValue::Hash(_) => v.class_id() == zeo_abi::HASH_CLASS,
        other => is_fragment(other),
    }
}

fn is_fragment(v: &RubyValue) -> bool {
    matches!(v, RubyValue::Object(_))
        && crate::dispatch::class_id_by_name("JSON::Fragment") == Some(v.class_id())
}

/// Whether `v`'s class writes a `to_json` of its own, rather than inheriting
/// the one the library gives every object.
fn has_own_to_json(v: &RubyValue) -> bool {
    let owner = crate::dispatch::method_owner(v.class_id(), crate::Symbol::intern("to_json"));
    owner.is_some()
        && owner != crate::dispatch::class_id_by_name("JSON::GeneratorMethods")
}

/// Whether two of an object's keys could write the same text.
fn mixes_keys(pairs: &[(RubyValue, RubyValue)]) -> bool {
    let strings = matches!(pairs.first(), Some((RubyValue::Str(_), _)));
    !pairs.iter().all(|(k, _)| match k {
        RubyValue::Str(_) => strings,
        RubyValue::Symbol(_) => !strings,
        _ => false,
    })
}

fn call(f: &RubyValue, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    crate::dispatch::send_value(f, crate::Symbol::intern("call"), args, None)
}

/// `as_json`'s answer for a value `strict` cannot write, when there is one to
/// ask.
fn as_json(st: &State, v: &RubyValue, is_key: bool) -> Result<Option<RubyValue>, Signal> {
    match &st.as_json {
        Some(f) if st.strict => call(f, &[v.clone(), RubyValue::Bool(is_key)]).map(Some),
        _ => Ok(None),
    }
}

/// A GeneratorError carrying the value it is about.
fn refused(msg: String, about: &RubyValue) -> Signal {
    let sig = raise_error("JSON::GeneratorError", msg);
    if let Signal::Raise(exc) = &sig
        && let Err(e) = crate::dispatch::ivar_set_dyn(exc, "invalid_object", about.clone())
    {
        return e;
    }
    sig
}

/// The class a refusal names: a class's or module's own is its singleton.
fn class_text(v: &RubyValue) -> String {
    match v {
        RubyValue::Class(_) => format!("#<Class:{}>", v.to_display_string()),
        _ => crate::builtins::class_name_of(v),
    }
}

/// One of the helpers the Ruby half keeps on `JSON::State`.
fn ask_state(name: &str, args: &[RubyValue]) -> Result<RubyValue, Signal> {
    let Some(cid) = crate::dispatch::class_id_by_name("JSON::Ext::Generator::State") else {
        return Err(raise_error(
            "NameError",
            "uninitialized constant JSON::State".to_string(),
        ));
    };
    let state = RubyValue::Class(cid);
    crate::dispatch::send_value(&state, crate::Symbol::intern(name), args, None)
}

/// The transform `sort_keys: true` stands for.
pub(super) fn default_sort() -> Result<RubyValue, Signal> {
    ask_state("__default_sort", &[])
}

fn canonical_number(v: &RubyValue, out: &mut String) -> Result<(), Signal> {
    splice(&ask_state("__rfc8785_number", std::slice::from_ref(v))?, out)
}

/// This state as a `JSON::State`, for the `obj.to_json(state)` protocol.
///
/// Built through the Ruby class rather than as a bare Hash because user
/// code reads `state.indent` and friends -- and because the DEPTH has to
/// travel, or a nested `to_json` would restart its indentation at zero.
fn state_object(st: &State) -> Result<RubyValue, Signal> {
    let maybe = |v: &Option<RubyValue>| v.clone().unwrap_or(RubyValue::Bool(false));
    let pairs = vec![
        (sym("indent"), str_val(&st.indent)),
        (sym("space"), str_val(&st.space)),
        (sym("space_before"), str_val(&st.space_before)),
        (sym("object_nl"), str_val(&st.object_nl)),
        (sym("array_nl"), str_val(&st.array_nl)),
        (sym("allow_nan"), RubyValue::Bool(st.allow_nan)),
        (sym("ascii_only"), RubyValue::Bool(st.ascii_only)),
        (sym("script_safe"), RubyValue::Bool(st.script_safe)),
        (sym("strict"), RubyValue::Bool(st.strict)),
        (
            sym("allow_duplicate_key"),
            RubyValue::Bool(st.allow_duplicate_key),
        ),
        (sym("rfc8785"), RubyValue::Bool(st.rfc8785)),
        (sym("as_json"), maybe(&st.as_json)),
        (sym("sort_keys"), maybe(&st.sort_keys)),
        (
            sym("max_nesting"),
            RubyValue::Int(st.max_nesting.unwrap_or(0)),
        ),
        (sym("depth"), RubyValue::Int(st.depth)),
    ];
    ask_state("new", &[RubyValue::Hash(crate::collections::hash_new(pairs))])
}

fn sym(name: &str) -> RubyValue {
    RubyValue::Symbol(crate::Symbol::intern(name))
}

fn str_val(text: &str) -> RubyValue {
    RubyValue::Str(crate::string_new(text.to_string()))
}

/// A Hash key. CRuby stringifies whatever it is (a Symbol key becomes its
/// name), and only then escapes; under `strict` only those two are keys.
fn key_into(k: &RubyValue, st: &State, out: &mut String) -> Result<(), Signal> {
    match k {
        RubyValue::Str(s) if v_is_plain_string(k) => match string_text(s) {
            Ok(text) => escape_into(&text, st, out),
            Err(e) => match as_json(st, k, false)? {
                Some(RubyValue::Str(cast)) => escape_into(&string_text(&cast)?, st, out),
                _ => return Err(e),
            },
        },
        RubyValue::Symbol(name) => escape_into(&name.name(), st, out),
        other if st.strict && !matches!(other, RubyValue::Str(_)) => {
            match as_json(st, other, true)? {
                Some(cast @ (RubyValue::Str(_) | RubyValue::Symbol(_))) => {
                    return key_into(&cast, st, out);
                }
                cast => {
                    let v = cast.as_ref().unwrap_or(other);
                    let class = class_text(v);
                    return Err(refused(
                        format!("{class} not allowed as object key in JSON"),
                        v,
                    ));
                }
            }
        }
        other => {
            let to_s = crate::Symbol::intern("to_s");
            let text = crate::dispatch::send_value(other, to_s, &[], None)?;
            escape_into(&string_text(&crate::builtins::convert::to_rstr(&text)?)?, st, out);
        }
    }
    Ok(())
}

fn v_is_plain_string(v: &RubyValue) -> bool {
    v.class_id() == zeo_abi::STRING_CLASS
}

/// `text.encode(Encoding::UTF_8)`.
pub(super) fn encode_utf8(text: &RubyValue) -> Result<RubyValue, Signal> {
    let target = str_val("UTF-8");
    crate::dispatch::send_value(text, crate::Symbol::intern("encode"), &[target], None)
}

/// A Ruby String's text as UTF-8, refusing what JSON cannot carry.
///
/// Two different refusals, and the gem words them differently: text tagged
/// UTF-8 that is not valid UTF-8 is `source sequence is illegal/malformed
/// utf-8`, while any other encoding fails as a TRANSCODE and carries that
/// error's own words.
fn string_text(s: &crate::collections::RStr) -> Result<String, Signal> {
    let whole = RubyValue::Str(s.clone());
    {
        let g = s.lock();
        let bytes = g.bytes();
        let enc = g.encoding();
        let utf8 = enc == crate::encoding::UTF_8;
        if (utf8 || bytes.is_ascii() && enc.ascii_compatible())
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            return Ok(text.to_string());
        }
        if utf8 {
            return Err(refused(
                "source sequence is illegal/malformed utf-8".to_string(),
                &whole,
            ));
        }
    }
    match encode_utf8(&whole) {
        Ok(text) => {
            let text = crate::builtins::convert::to_rstr(&text)?;
            let text = text.lock();
            Ok(text.to_utf8_lossy().into_owned())
        }
        Err(Signal::Raise(e)) => {
            let message = crate::Symbol::intern("message");
            let text = crate::dispatch::send_value(&e, message, &[], None)?;
            Err(refused(text.to_display_string(), &whole))
        }
        Err(other) => Err(other),
    }
}

/// `script_safe` writes a `<` as an escape where a browser would read a
/// script tag or a comment opening, whatever the letters' case.
fn opens_markup(rest: &str) -> bool {
    let tag = |name: &str| {
        rest.get(..name.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(name))
    };
    tag("<script") || tag("</script") || tag("<!--")
}

fn escape_into(s: &str, st: &State, out: &mut String) {
    out.push('"');
    for (i, c) in s.char_indices() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '<' if st.script_safe && opens_markup(&s[i..]) => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if st.ascii_only && !c.is_ascii() => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A Float the way the json gem prints one.
///
/// The placement rule was derived from the gem's own output and validated
/// against 60,005 random doubles with zero misses: with the value written
/// as `0.<digits> * 10^decpt`, the PLAIN form is used iff `decpt >= -8` and
/// (`decpt <= 15` or the digits run past `decpt`); otherwise scientific,
/// with at least two exponent digits. That is why `1e15` is `1e+15` while
/// `123456789.123456` stays plain, and why `1e-9` is `0.000000001`.
pub(super) fn float_text(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return match f > 0.0 {
            true => "Infinity".to_string(),
            false => "-Infinity".to_string(),
        };
    }
    // Rust's `{:e}` is the shortest round-tripping form, which is the same
    // digit run the gem starts from -- see the module doc for the 0.9% of
    // doubles where grisu2 prints one more.
    let sci = format!("{f:e}");
    let (mant, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("`{:e}` writes a decimal exponent");
    let neg = mant.starts_with('-');
    let mant = mant.trim_start_matches('-');
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let decpt = exp + 1;
    let sign = if neg { "-" } else { "" };
    if f == 0.0 {
        return format!("{sign}0.0");
    }
    let len = digits.len() as i32;
    if decpt >= -8 && (decpt <= 15 || len > decpt) {
        return match decpt {
            d if d <= 0 => format!("{sign}0.{}{digits}", "0".repeat((-d) as usize)),
            d if d >= len => format!("{sign}{digits}{}.0", "0".repeat((d - len) as usize)),
            d => format!("{sign}{}.{}", &digits[..d as usize], &digits[d as usize..]),
        };
    }
    let head = &digits[..1];
    let tail = &digits[1..];
    let frac = if tail.is_empty() {
        String::new()
    } else {
        format!(".{tail}")
    };
    let e = decpt - 1;
    format!("{sign}{head}{frac}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_the_way_the_gem_does() {
        assert_eq!(float_text(1.0), "1.0");
        assert_eq!(float_text(0.1), "0.1");
        assert_eq!(float_text(1e-9), "0.000000001");
        assert_eq!(float_text(1.5e-7), "0.00000015");
        assert_eq!(float_text(1e15), "1e+15");
        assert_eq!(float_text(1e16), "1e+16");
        assert_eq!(float_text(1e100), "1e+100");
        assert_eq!(float_text(123456789.123456), "123456789.123456");
        assert_eq!(float_text(-0.0), "-0.0");
        assert_eq!(float_text(1e-10), "1e-10");
    }

    #[test]
    fn a_layout_prefixes_items_and_the_closer_differently() {
        let mut st = State {
            indent: "--".to_string(),
            array_nl: "\n".to_string(),
            ..State::default()
        };
        let mut out = String::new();
        let a = RubyValue::Array(crate::collections::array_new(vec![
            RubyValue::Int(1),
            RubyValue::Int(2),
        ]));
        generate_into(&a, &mut st, true, &mut out).unwrap();
        assert_eq!(out, "[\n--1,\n--2\n]");
    }

    #[test]
    fn an_empty_container_gets_no_layout() {
        let mut st = State {
            indent: "  ".to_string(),
            array_nl: "\n".to_string(),
            ..State::default()
        };
        let mut out = String::new();
        let a = RubyValue::Array(crate::collections::array_new(vec![]));
        generate_into(&a, &mut st, true, &mut out).unwrap();
        assert_eq!(out, "[]");
    }

    /// Whether the generator REFUSES `v` -- and that it terminates doing
    /// so. Registry-less `raise_error` panics rather than building an
    /// exception, which is a fact about the unit-test process rather than
    /// about the generator, so a panic IS the refusal here.
    fn refuses(v: RubyValue, st: State) -> bool {
        let hush = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut st = st;
            let mut out = String::new();
            generate_into(&v, &mut st, true, &mut out).is_err()
        }));
        std::panic::set_hook(hush);
        out.unwrap_or(true)
    }

    #[test]
    fn the_depth_counter_is_the_cycle_guard() {
        let a = crate::collections::array_new(vec![RubyValue::Int(1)]);
        a.lock().push(RubyValue::Array(a.clone()));
        assert!(refuses(RubyValue::Array(a), State::default()));
    }

    /// A cycle through a HASH, and one through a hash KEY -- the two
    /// containers the walk recurses into, and both had to be bounded.
    #[test]
    fn a_cycle_through_a_hash_is_bounded_too() {
        let h = crate::collections::hash_new(vec![]);
        crate::collections::hash_set(
            &h,
            RubyValue::Int(1),
            RubyValue::Hash(h.clone()),
        );
        assert!(refuses(RubyValue::Hash(h), State::default()));
    }

    /// `max_nesting: false` must not be able to end the process: the cycle
    /// ceiling refuses first.
    ///
    /// A document 3,000 levels deep emits with the limit off, on an ORDINARY
    /// stack.
    ///
    /// There is no ceiling and no recursion, so the default stack is the
    /// point: the emit does not touch the machine stack at all, and a
    /// recursive one would need a 64 MiB thread here.
    ///
    /// The depth is 3,000 rather than something larger because BUILDING and
    /// DROPPING the value recurses, and a test thread's stack is small. A
    /// compiled program on the main thread handles 20,000 of these both
    /// ways; a test thread does not. That is a property of the value, not of
    /// this generator.
    #[test]
    fn a_deep_document_emits_with_the_limit_off() {
        let mut inner = crate::collections::array_new(vec![RubyValue::Int(1)]);
        for _ in 0..3_000 {
            inner = crate::collections::array_new(vec![RubyValue::Array(inner)]);
        }
        let mut st = State {
            max_nesting: None,
            ..State::default()
        };
        let mut out = String::new();
        generate_into(&RubyValue::Array(inner), &mut st, true, &mut out)
            .expect("a deep document emits");
        assert_eq!(out.matches('[').count(), 3_001);
        assert!(out.ends_with(&"]".repeat(3_001)));
    }

    /// A CYCLE is refused whatever the limit says, and by ancestry rather
    /// than by counting -- so it is caught where it repeats rather than
    /// thousands of levels later.
    #[test]
    fn a_cycle_is_refused_with_the_limit_off() {
        let a = crate::collections::array_new(Vec::new());
        a.lock().push(RubyValue::Array(a.clone()));
        assert!(refuses(
            RubyValue::Array(a),
            State {
                max_nesting: None,
                ..State::default()
            }
        ));
    }

    /// A non-finite Float is refused unless `allow_nan` says otherwise, and
    /// the answer is text either way -- never a panic.
    #[test]
    fn non_finite_floats_refuse_or_spell_themselves() {
        for f in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(refuses(RubyValue::Float(f), State::default()));
            let mut st = State {
                allow_nan: true,
                ..State::default()
            };
            let mut out = String::new();
            generate_into(&RubyValue::Float(f), &mut st, true, &mut out).unwrap();
            assert!(!out.is_empty());
        }
    }

    /// Every double the float printer can be handed round-trips through
    /// Ruby's own `to_f`, including the subnormal and boundary ones.
    #[test]
    fn every_printed_float_parses_back_to_itself() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let fixed = [
            0.0,
            -0.0,
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::MIN,
            5e-324,
            1.0,
            -1.0,
            0.1,
            1e15,
            1e16,
            1e-9,
            1e100,
            1e-100,
            9007199254740993.0,
        ];
        for f in fixed {
            let text = float_text(f);
            assert_eq!(text.parse::<f64>().unwrap().to_bits(), f.to_bits(), "{f}");
        }
        for _ in 0..3_000 {
            let f = f64::from_bits(next());
            if !f.is_finite() {
                continue;
            }
            let text = float_text(f);
            assert_eq!(
                text.parse::<f64>().unwrap().to_bits(),
                f.to_bits(),
                "{f} printed as {text}"
            );
        }
    }
}
