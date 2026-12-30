//! The superclasses an extension's C declares, read from its source.
//!
//! A gem's Ruby half reopens what its C half defines: bigdecimal's C says
//! `rb_define_class("BigDecimal", rb_cNumeric)` and its Ruby says a bare
//! `class BigDecimal`. zeo fixes a class's parent at compile time, and the
//! Ruby alone makes it `Object`, so every inherited method was missing and a
//! later `class BigDecimal < Numeric` was a `superclass mismatch`.
//!
//! [`ruby_declarations`] writes the C's answer down as Ruby, which the loader
//! compiles in right after the load of the extension. A class under plain
//! `Object` is written too: a program's `class Mine < StringIO` needs the
//! compiler to know `StringIO` is a class, and one that only C defines is
//! named nowhere else. Each line runs only if
//! the extension did define the class, so an `#ifdef` that dropped one at
//! build time drops it here too.
//!
//! A class the C asks about first (`rb_const_defined_at`) belongs to someone
//! else, and is left out: oj makes a `JSON::NestingError` only where the json
//! gem has not, and with a different parent.
//!
//! This is a text scan, not a C parser. A name it cannot follow is left out,
//! which leaves that class as it was without the scan.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// One `rb_define_class`/`rb_define_module`.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Definition {
    is_module: bool,
    /// `None` for a module and for a parent the scan cannot name.
    superclass: Option<String>,
}

/// What a C variable holds, by its Ruby path. `None` is a variable two files
/// use for different classes.
type Vars = HashMap<String, Option<String>>;

const CALLS: &[&str] = &[
    "rb_define_class",
    "rb_define_class_under",
    "rb_define_module",
    "rb_define_module_under",
    "rb_const_get",
    "rb_const_get_at",
    "rb_path2class",
    "rb_const_defined",
    "rb_const_defined_at",
];

/// Ruby source restating every class the C under `dir` defines with a parent
/// the scan can name, or `None` when there is none.
///
/// `known` answers for a parent the gem does not define itself: openssl's
/// `Digest` descends from the digest library's `Digest::Class`.
pub fn ruby_declarations(dir: &Path, known: &dyn Fn(&str) -> bool) -> Option<String> {
    let texts: Vec<String> = super::c_sources(dir)
        .iter()
        .filter_map(|f| std::fs::read(f).ok())
        .map(|bytes| code_only(&String::from_utf8_lossy(&bytes)))
        .collect();
    declarations(&texts, known)
}

fn declarations(texts: &[String], known: &dyn Fn(&str) -> bool) -> Option<String> {
    // One file's variable is defined by another, so the shared table is read
    // until it settles; a chain across files is never this long.
    let mut shared = Vars::new();
    for _ in 0..4 {
        let mut next = Vars::new();
        for text in texts {
            for (name, path) in (Scan::new(&shared)).run(text).vars {
                next.entry(name)
                    .and_modify(|held| {
                        if *held != path {
                            *held = None;
                        }
                    })
                    .or_insert(path);
            }
        }
        if next == shared {
            break;
        }
        shared = next;
    }
    let mut defs: BTreeMap<String, Definition> = BTreeMap::new();
    let mut disputed = HashSet::new();
    for text in texts {
        let scan = Scan::new(&shared).run(text);
        disputed.extend(scan.asked);
        for (path, def) in scan.defs {
            if *defs.entry(path.clone()).or_insert_with(|| def.clone()) != def {
                disputed.insert(path);
            }
        }
    }
    defs.retain(|path, _| !disputed.contains(path));

    let mut out = Emitter {
        defs: &defs,
        known,
        done: HashMap::new(),
        text: String::new(),
    };
    for (path, def) in &defs {
        if def.superclass.is_some() {
            out.emit(path);
        }
    }
    (!out.text.is_empty()).then_some(out.text)
}

struct Emitter<'a> {
    defs: &'a BTreeMap<String, Definition>,
    known: &'a dyn Fn(&str) -> bool,
    /// Whether each path was written, marked false while it is in progress so
    /// a cycle ends.
    done: HashMap<String, bool>,
    text: String,
}

impl Emitter<'_> {
    /// Writes `path`, after everything its own line names.
    fn emit(&mut self, path: &str) -> bool {
        if let Some(&written) = self.done.get(path) {
            return written;
        }
        self.done.insert(path.to_string(), false);
        let Some(def) = self.defs.get(path) else {
            return false;
        };
        let outer_known = path
            .rsplit_once("::")
            .is_none_or(|(outer, _)| is_core(outer) || self.emit(outer));
        if !outer_known {
            return false;
        }
        let line = match (&def.superclass, def.is_module) {
            (_, true) => format!("module ::{path}; end"),
            (Some(s), false) if s == "Object" => format!("class ::{path}; end"),
            (Some(s), false) if self.emit(s) || is_core(s) || (self.known)(s) => {
                format!("class ::{path} < ::{s}; end")
            }
            _ => return false,
        };
        self.text.push_str(&line);
        // `const_defined?` and not `defined?`, which the compiler would
        // answer from the source alone.
        self.text
            .push_str(&format!(" if ::Object.const_defined?(\"{path}\")\n"));
        self.done.insert(path.to_string(), true);
        true
    }
}

/// Whether a `VALUE` global of the C API stands for `path`.
fn is_core(path: &str) -> bool {
    core_names().any(|(_, ruby)| ruby == path)
}

#[cfg(feature = "capi")]
fn core_names() -> impl Iterator<Item = (&'static str, String)> {
    zeo_capi::globals::names()
}

#[cfg(not(feature = "capi"))]
fn core_names() -> impl Iterator<Item = (&'static str, String)> {
    std::iter::empty()
}

/// One file's walk, in source order: a variable reused for a second class
/// holds the second one from there on.
struct Scan<'a> {
    shared: &'a Vars,
    vars: Vars,
    defs: Vec<(String, Definition)>,
    /// The paths it asks about before it defines them.
    asked: Vec<String>,
}

impl<'a> Scan<'a> {
    fn new(shared: &'a Vars) -> Scan<'a> {
        Scan {
            shared,
            vars: Vars::new(),
            defs: Vec::new(),
            asked: Vec::new(),
        }
    }

    fn run(mut self, text: &str) -> Scan<'a> {
        let mut at = 0;
        while let Some(found) = text[at..].find("rb_") {
            let start = at + found;
            let word = leading_word(&text[start..]);
            at = start + word.len().max(1);
            let inside_word = text[..start].ends_with(is_word);
            if inside_word || !CALLS.contains(&word) {
                continue;
            }
            let Some(args) = arguments(&text[start + word.len()..]) else {
                continue;
            };
            let value = self.call(word, &args);
            for name in assigned_names(&text[..start]) {
                self.vars.insert(name.to_string(), value.clone());
            }
        }
        self
    }

    /// The Ruby path a call answers, recording the definition it makes.
    fn call(&mut self, name: &str, args: &[&str]) -> Option<String> {
        let (outer, args) = match name {
            "rb_define_class_under"
            | "rb_define_module_under"
            | "rb_const_get"
            | "rb_const_get_at"
            | "rb_const_defined"
            | "rb_const_defined_at" => (Some(self.value(args.first()?)?), &args[1..]),
            _ => (None, args),
        };
        let leaf = constant_name(args.first()?)?;
        let path = match outer.as_deref() {
            None | Some("Object") => leaf.to_string(),
            Some(outer) => format!("{outer}::{leaf}"),
        };
        if name.starts_with("rb_const_defined") {
            self.asked.push(path);
            return None;
        }
        let is_module = name.starts_with("rb_define_module");
        if is_module || name.starts_with("rb_define_class") {
            let superclass = match is_module {
                true => None,
                false => args.get(1).and_then(|a| self.value(a)),
            };
            self.defs.push((
                path.clone(),
                Definition {
                    is_module,
                    superclass,
                },
            ));
        }
        Some(path)
    }

    /// The Ruby path an argument stands for: a variable, one of the C API's
    /// own globals, or a call written in place.
    fn value(&mut self, arg: &str) -> Option<String> {
        let arg = arg.trim();
        let word = leading_word(arg);
        let rest = &arg[word.len()..];
        if CALLS.contains(&word) {
            return self.call(word, &arguments(rest)?);
        }
        if word.is_empty() || !rest.trim().is_empty() {
            return None;
        }
        if let Some(held) = self.vars.get(word).or_else(|| self.shared.get(word)) {
            return held.clone();
        }
        core_names().find(|(c, _)| *c == word).map(|(_, ruby)| ruby)
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn leading_word(s: &str) -> &str {
    &s[..s.find(|c| !is_word(c)).unwrap_or(s.len())]
}

/// The constant an argument names: `"Foo"`, or `rb_intern("Foo")` and its
/// relatives.
fn constant_name(arg: &str) -> Option<&str> {
    let arg = arg.trim();
    let quoted = match arg.starts_with("rb_intern") {
        true => arg.split_once('(')?.1.trim().strip_suffix(')')?.trim(),
        false => arg,
    };
    let name = quoted.strip_prefix('"')?.strip_suffix('"')?;
    let valid = name.split("::").all(|part| {
        part.starts_with(|c: char| c.is_ascii_uppercase()) && part.chars().all(is_word)
    });
    valid.then_some(name)
}

/// The variables a call's value is assigned to, given the text before it:
/// `a = b = rb_define_class(...)` answers both.
fn assigned_names(before: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = before.trim_end();
    while let Some(left) = rest.strip_suffix('=') {
        let left = left.trim_end();
        let start = left.rfind(|c| !is_word(c)).map_or(0, |i| i + 1);
        if start == left.len() {
            break;
        }
        names.push(&left[start..]);
        rest = left[..start].trim_end();
    }
    names
}

/// A call's arguments, split at the commas outside any nested call.
fn arguments(after_name: &str) -> Option<Vec<&str>> {
    let body = after_name.trim_start().strip_prefix('(')?;
    let mut args = Vec::new();
    let (mut depth, mut start, mut quoted, mut escaped) = (0, 0, false, false);
    for (i, c) in body.char_indices() {
        if quoted {
            quoted = escaped || c != '"';
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' => depth += 1,
            ')' if depth == 0 => {
                args.push(&body[start..i]);
                return Some(args);
            }
            ')' => depth -= 1,
            ',' if depth == 0 => {
                args.push(&body[start..i]);
                start = i + 1;
            }
            // A statement ended inside the call: not one.
            ';' => return None,
            _ => {}
        }
    }
    None
}

/// `text` with its comments and `#define` bodies blanked. RDoc comments in an
/// extension repeat its `rb_define_class` calls with stand-in names.
fn code_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let (mut quote, mut escaped) = (None, false);
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if !escaped && (c == q || c == '\n') {
                quote = None;
            }
            escaped = c == '\\' && !escaped;
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                out.push('\n');
            }
            ('"' | '\'', _) => {
                quote = Some(c);
                escaped = false;
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    let mut continued = false;
    out.lines()
        .filter(|line| {
            let directive = continued || line.trim_start().starts_with('#');
            continued = directive && line.ends_with('\\');
            !directive
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(all(test, feature = "capi"))]
mod tests {
    use super::*;

    fn declared(files: &[&str]) -> String {
        let texts: Vec<String> = files.iter().map(|f| code_only(f)).collect();
        declarations(&texts, &|name| name == "Library::Base").unwrap_or_default()
    }

    #[test]
    fn a_core_superclass_is_restated() {
        assert_eq!(
            declared(&[r#"
                /* rb_cFoo = rb_define_class("Commented", rb_cString); */
                rb_cBigDecimal = rb_define_class("BigDecimal", rb_cNumeric);
                rb_define_class("Plain", rb_cObject);
            "#]),
            "class ::BigDecimal < ::Numeric; end if ::Object.const_defined?(\"BigDecimal\")\n\
             class ::Plain; end if ::Object.const_defined?(\"Plain\")\n"
        );
    }

    /// oj: the json gem's class has another parent, so the C's is a guess.
    #[test]
    fn a_class_the_c_asks_about_first_is_left_out() {
        let text = declared(&[r#"
            json = rb_define_module("JSON");
            if (rb_const_defined_at(json, rb_intern("NestingError"))) {
                rb_const_get(json, rb_intern("NestingError"));
            } else {
                rb_define_class_under(json, "NestingError", rb_eStandardError);
            }
            rb_define_class_under(json, "Mine", rb_eStandardError);
        "#]);
        assert!(!text.contains("NestingError"), "{text}");
        assert!(
            text.contains("class ::JSON::Mine < ::StandardError"),
            "{text}"
        );
    }

    /// digest: each algorithm's file reads `Digest::Base` back by name, and
    /// `digest.c` holds it in a variable.
    #[test]
    fn a_parent_another_file_defines_is_followed() {
        let text = declared(&[
            r#"rb_mDigest = rb_define_module("Digest");
               rb_cDigest_Class = rb_define_class_under(rb_mDigest, "Class", rb_cObject);
               rb_cDigest_Base = rb_define_class_under(rb_mDigest, "Base", rb_cDigest_Class);"#,
            r#"mDigest = rb_define_module("Digest"); /* let rdoc know */
               cBase = rb_const_get(mDigest, rb_intern_const("Base"));
               c = rb_define_class_under(mDigest, "MD5", cBase);"#,
        ]);
        assert_eq!(
            text,
            "module ::Digest; end if ::Object.const_defined?(\"Digest\")\n\
             class ::Digest::Class; end if ::Object.const_defined?(\"Digest::Class\")\n\
             class ::Digest::Base < ::Digest::Class; end if ::Object.const_defined?(\"Digest::Base\")\n\
             class ::Digest::MD5 < ::Digest::Base; end if ::Object.const_defined?(\"Digest::MD5\")\n"
        );
    }

    #[test]
    fn a_parent_another_library_defines_is_named() {
        assert_eq!(
            declared(&[
                r#"c = rb_define_class("Mine", rb_path2class("Library::Base"));
                          rb_define_class("Stray", rb_path2class("Nobody::Knows"));"#
            ]),
            "class ::Mine < ::Library::Base; end if ::Object.const_defined?(\"Mine\")\n"
        );
    }

    #[test]
    fn a_reused_variable_holds_its_latest_class() {
        let text = declared(&[r#"
            VALUE m = rb_define_module("M"), e;
            e = rb_define_class_under(m, "A", rb_eStandardError);
            e = rb_define_class_under(m, "B", e);
        "#]);
        assert!(text.contains("class ::M::B < ::M::A;"), "{text}");
    }

    #[test]
    fn a_name_the_scan_cannot_follow_is_left_out() {
        assert_eq!(
            declared(&[r#"
                rb_define_class("Computed", pick_parent());
                rb_define_class_under(unknown, "Lost", rb_cString);
                rb_define_class(name, rb_cString);
            "#]),
            ""
        );
        // Two answers for one class, which only the preprocessor can settle.
        assert_eq!(
            declared(&[r#"rb_define_class("Two", rb_cString);
                          rb_define_class("Two", rb_cArray);"#]),
            ""
        );
    }
}
