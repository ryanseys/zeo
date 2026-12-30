//! `Symbol` (CRuby symbol.c/string.c) -- the instance surface. The
//! case/succ rows delegate to `string.rs`'s shared helpers and re-intern;
//! `to_proc` builds the `&:name` block (one dynamic dispatch per call).

use crate::builtins::arg_error;
use crate::builtins::inherited_row;
use crate::{RProc, RubyValue, Symbol};
use zeo_macros::ruby_class;

fn recv_sym(recv: &RubyValue) -> Symbol {
    match recv {
        RubyValue::Symbol(s) => *s,
        _ => unreachable!("Symbol table row dispatched on a non-Symbol receiver"),
    }
}

/// Every operator method name that prints as a bare symbol (`:+`, `:<=>`,
/// `:[]=`, `` :` ``) rather than a quoted one.
const OPERATOR_NAMES: &[&str] = &[
    "+", "-", "*", "/", "%", "**", "==", "===", "!=", "=~", "!~", "<", "<=", ">", ">=", "<=>",
    "<<", ">>", "&", "|", "^", "~", "!", "+@", "-@", "[]", "[]=", "`",
];

/// Whether a symbol name must be quoted in `inspect` (`:"a b"`) rather than
/// printed bare (`:abc`). Mirrors CRuby's `rb_str_symname_p`: a name prints
/// bare when it is an operator method, a plain identifier/constant, an
/// `@ivar`/`@@cvar`/`$gvar`, or a method name with a single trailing `?`, `!`,
/// or `=`. Everything else (spaces, leading digits, empty, punctuation) quotes.
/// Non-ASCII letters count as identifier characters, so `:café` and `:λ` print
/// bare while `:"😀"` (a non-letter) quotes.
pub(crate) fn needs_quoting(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    if OPERATOR_NAMES.contains(&name) {
        return false;
    }
    // Sigil-prefixed names: an @ivar, @@cvar, or $gvar whose remainder is a
    // plain identifier prints bare; the bare sigil (`:@`) does not. A `$` also
    // takes ruby's special-global spellings, which are not identifiers.
    if let Some(rest) = name.strip_prefix('$')
        && is_special_global(rest)
    {
        return false;
    }
    for sigil in ["@@", "@", "$"] {
        if let Some(rest) = name.strip_prefix(sigil) {
            return !is_plain_ident(rest);
        }
    }
    if is_plain_ident(name) {
        return false;
    }
    // A method name may carry one trailing `?`, `!`, or `=` (`foo?`, `baz=`);
    // the character must be last (`foo?bar` still quotes).
    if let Some(body) = name
        .strip_suffix(['?', '!', '='])
        .filter(|b| !b.is_empty() && is_plain_ident(b))
    {
        let _ = body;
        return false;
    }
    true
}

/// The part after a `$` in one of ruby's special global names, which print
/// bare even though they are not identifiers. Mirrors `is_special_global_name`:
/// one punctuation character from a fixed set, `$0`, a run of digits, or `$-`
/// with exactly one alphanumeric after it. The name must end there, so `$00`
/// and `$-ab` quote.
fn is_special_global(rest: &str) -> bool {
    const PUNCT: &[char] = &[
        '~', '*', '$', '?', '!', '@', '/', '\\', ';', ',', '.', '=', ':', '<', '>', '"', '&', '`',
        '\'', '+', '0',
    ];
    let mut chars = rest.chars();
    match chars.next() {
        None => false,
        Some('-') => {
            matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric()) && chars.next().is_none()
        }
        Some(c) if PUNCT.contains(&c) => chars.next().is_none(),
        Some(c) if c.is_ascii_digit() => rest.bytes().all(|b| b.is_ascii_digit()),
        Some(_) => false,
    }
}

/// A bare Ruby identifier: an underscore, an ASCII letter, or ANY non-ASCII
/// character to start, then underscores/ASCII-alphanumerics/non-ASCII. Ruby
/// treats every multibyte character as an identifier character in a symbol
/// name, so `:café`, `:λ`, and even `:😀` print bare, while ASCII punctuation
/// (a space, a leading digit) forces quoting.
fn is_plain_ident(s: &str) -> bool {
    // A non-ASCII character counts as an identifier character only when it
    // is one ruby would PRINT: an unassigned or noncharacter codepoint is
    // not, so `:"\u{FFFE}"` quotes where `:あ` does not.
    let ident_char = |c: char| !c.is_ascii() && !crate::encoding::escapes_in_inspect(c as u32);
    let is_start = |c: char| c == '_' || c.is_ascii_alphabetic() || ident_char(c);
    let is_cont = |c: char| c == '_' || c.is_ascii_alphanumeric() || ident_char(c);
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if is_start(c) => {}
        _ => return false,
    }
    chars.all(is_cont)
}

/// A symbol's `inspect` form: `:name` when the name prints bare, else `:"..."`
/// with the name escaped exactly as `String#inspect` would.
pub(crate) fn inspect_name(name: &str) -> String {
    if needs_quoting(name) {
        format!(":{}", quoted_name(name))
    } else {
        format!(":{name}")
    }
}

/// A symbol name escaped and quoted like a string literal (`a b` -> `"a b"`),
/// reusing the encoding-aware string inspector so control characters, quotes,
/// and non-ASCII text match `String#inspect` byte-for-byte.
pub(crate) fn quoted_name(name: &str) -> String {
    crate::encoding::inspect(&crate::encoding::StrBuf::from_utf8(name.to_string()))
}

/// Whether a name that already prints bare as a symbol also reads as a hash
/// label. See [`inspect_key`].
fn bare_label(name: &str) -> bool {
    const TRAILING: &[char] = &[
        '+', '-', '*', '/', '`', '%', '^', '&', '|', ']', '<', '=', '>', '~', '@',
    ];
    !name.starts_with(['@', '$', '!']) && !name.ends_with(TRAILING)
}

/// A Struct/Data member label in `#<struct ...>` inspect: bare when the name is
/// a plain local-variable identifier (`name=`), otherwise the member's symbol
/// literal (`:verbose?=`, `:+=`). This is stricter than `inspect_name`'s bare
/// rule -- an operator or `?`/`!`-suffixed member still takes the leading colon.
pub(crate) fn struct_member_label(name: &str) -> String {
    if is_plain_ident(name) {
        name.to_string()
    } else {
        inspect_name(name)
    }
}

/// [`inspect_name`] for the symbol itself, whose name may be in an encoding
/// that has no place in the UTF-8 text around it. Such a name is quoted, with
/// its characters escaped.
pub(crate) fn inspect(sym: Symbol) -> String {
    match plain_name(sym) {
        Some(name) => format!(":{name}"),
        None => format!(":{}", crate::encoding::inspect(&sym.to_buf())),
    }
}

/// A symbol hash key in the `name:` shorthand: bare when the name reads back
/// as a label (`{a: 1}`), otherwise quoted (`{"k space": 2}`, `{"+": 3}`).
///
/// STRICTER than [`needs_quoting`], and deliberately so -- `:+` prints bare as
/// a symbol but `{+: 1}` is not a hash literal anyone can paste back. Mirrors
/// CRuby's `symbol_key_needs_quote`: on top of the symbol rule, a leading `@`,
/// `$`, or `!` quotes, and so does a trailing operator character.
pub(crate) fn inspect_key(sym: Symbol) -> String {
    match plain_name(sym) {
        Some(name) if bare_label(name) => name.to_string(),
        _ => crate::encoding::inspect(&sym.to_buf()),
    }
}

/// The name as text, when it prints without quotes.
fn plain_name(sym: Symbol) -> Option<&'static str> {
    let enc = sym.encoding();
    let ascii = enc.ascii_compatible() && !enc.is_dummy() && sym.bytes().is_ascii();
    if !ascii && enc != crate::encoding::UTF_8 {
        return None;
    }
    let name = std::str::from_utf8(sym.bytes()).ok()?;
    (!needs_quoting(name)).then_some(name)
}

/// The name as a new String, in the bytes and encoding it was interned with.
fn name_str(sym: Symbol) -> RubyValue {
    RubyValue::Str(crate::string_wrap(sym.to_buf()))
}

/// A row that answers as `String`'s does for the symbol's name.
macro_rules! name_row {
    ($name:literal, $recv:expr_2021, $args:expr_2021, $block:expr_2021) => {
        inherited_row!(string, $name, &name_str(recv_sym($recv)), $args, $block)
    };
}

/// A row that answers as `String`'s does for two symbols' names, and nil for
/// anything but a symbol.
macro_rules! two_names_row {
    ($name:literal, $recv:expr_2021, $other:expr_2021) => {
        match $other {
            RubyValue::Symbol(other) => name_row!($name, $recv, &[name_str(*other)], None),
            _ => Ok(RubyValue::Nil),
        }
    };
}

/// `Symbol#to_proc`'s conversion -- also the `&:name` block-argument path
/// (`emit_block_option` routes every `&expr` through
/// `block_arg_to_proc`).
pub(crate) fn symbol_to_proc(name: Symbol) -> RubyValue {
    // CRuby reports `:name.to_proc.arity` as -2 (one required receiver plus
    // optional trailing args), and `:name.to_proc.lambda?` as true.
    // Built with the BLOCK-aware constructor: a symbol proc forwards whatever
    // block it was called with, so `:map.to_proc.call([1,2]) { |x| x * 3 }`
    // runs the block instead of answering an Enumerator. Dropping the block
    // was invisible until something called the proc with one.
    let p: RProc = crate::rproc::ProcBuilder::from_rust(
        move |_self: &RubyValue, args: &[RubyValue], block: Option<RubyValue>| {
            let Some((recv, rest)) = args.split_first() else {
                return Err(arg_error!("no receiver given"));
            };
            crate::dispatch::send_value(recv, name, rest, block)
        },
        RubyValue::Nil,
        -2,
        true,
    )
    .symbol_origin(name)
    .build();
    RubyValue::Proc(p)
}

/// `&:name` where a `using` covers it: each call asks `candidates` first, and
/// asks again every time, since a `using` may fill its slot after the proc was
/// made. No [`symbol_origin`](crate::rproc::ProcBuilder::symbol_origin): that
/// invites callers to send the name themselves.
pub(crate) fn refined_symbol_to_proc(
    name: Symbol,
    candidates: impl Fn() -> Vec<(zeo_abi::ClassId, zeo_abi::ClassId, bool)> + Send + Sync + 'static,
) -> RubyValue {
    let p: RProc = crate::rproc::ProcBuilder::from_rust(
        move |_self: &RubyValue, args: &[RubyValue], block: Option<RubyValue>| {
            let Some((recv, rest)) = args.split_first() else {
                return Err(arg_error!("no receiver given"));
            };
            crate::dispatch::refined_send_in(0, recv, name, rest, block, &candidates(), true)
        },
        RubyValue::Nil,
        -2,
        true,
    )
    .build();
    RubyValue::Proc(p)
}

ruby_class! {
    Symbol = zeo_abi::SYMBOL_CLASS < zeo_abi::OBJECT_CLASS;
    include zeo_abi::COMPARABLE_CLASS;

    // `Symbol.all_symbols` -- every symbol interned so far, in intern order.
    // Nothing is ever removed from the interner, so this only grows.
    def self."all_symbols"(_recv) {
        let all = (0..crate::Symbol::count())
            .map(|i| RubyValue::Symbol(crate::Symbol::from_u32(i as u32)))
            .collect();
        Ok(RubyValue::Array(crate::array_new(all)))
    }

    def "to_s" | "id2name" (recv) {
        // The EXACT interned bytes and encoding, not the lossy text -- a
        // symbol minted from a non-UTF-8 string spells it back verbatim.
        let sym = recv_sym(recv);
        Ok(RubyValue::Str(crate::string_from_bytes(
            sym.bytes().to_vec(),
            sym.encoding(),
        )))
    }
    // `Symbol#name` returns a FROZEN String (unlike `to_s`, which is a fresh
    // mutable copy) -- CRuby caches and freezes it.
    def "name" (recv) {
        let sym = recv_sym(recv);
        let s = crate::string_from_bytes(sym.bytes().to_vec(), sym.encoding());
        s.set_frozen();
        Ok(RubyValue::Str(s))
    }
    def "to_sym" | "intern" (recv) {
        Ok(recv.clone())
    }
    def "encoding" (recv) {
        Ok(crate::builtins::encoding::encoding_value(recv_sym(recv).encoding()))
    }
    def "inspect" (recv) {
        Ok(RubyValue::Str(crate::string_new(inspect(recv_sym(recv)))))
    }
    def "length" | "size" (recv) { name_row!("length", recv, &[], None) }
    def "empty?" (recv) {
        Ok(RubyValue::Bool(recv_sym(recv).bytes().is_empty()))
    }
    def "<=>" (recv, other) {
        if let RubyValue::Symbol(other) = other {
            let order = recv_sym(recv).bytes().cmp(other.bytes());
            // Names with the same bytes still differ if their encodings do.
            if order.is_ne() {
                return Ok(RubyValue::Int(order as i64));
            }
        }
        two_names_row!("<=>", recv, other)
    }
    def "==" (recv, other) {
        Ok(RubyValue::Bool(recv.rb_eq(other)))
    }
    // These read the symbol's NAME as a string, so they are the matching
    // `String` rows (a Symbol is name-plus-identity).
    def "[]" | "slice"(recv, *args, &_block) { name_row!("[]", recv, args, None) }
    def "=~" arity 1 (recv, *args, &block) { name_row!("=~", recv, args, block) }
    def "match"(recv, *args, &block) { name_row!("match", recv, args, block) }
    def "match?"(recv, *args, &block) { name_row!("match?", recv, args, block) }
    def "start_with?"(recv, *args, &block) { name_row!("start_with?", recv, args, block) }
    def "end_with?"(recv, *args, &block) { name_row!("end_with?", recv, args, block) }
    def "casecmp" (recv, other) { two_names_row!("casecmp", recv, other) }
    def "casecmp?" (recv, other) { two_names_row!("casecmp?", recv, other) }
    // The four take ruby's case-mapping options, same as String's.
    def "upcase" cfunc (recv, *_opts) { reintern(name_row!("upcase", recv, __args, None)) }
    def "downcase" cfunc (recv, *_opts) { reintern(name_row!("downcase", recv, __args, None)) }
    def "capitalize" cfunc (recv, *_opts) { reintern(name_row!("capitalize", recv, __args, None)) }
    def "swapcase" cfunc (recv, *_opts) { reintern(name_row!("swapcase", recv, __args, None)) }
    def "succ" | "next" (recv) {
        let sym = recv_sym(recv);
        let next = crate::builtins::string::succ(&sym.to_buf());
        Ok(RubyValue::Symbol(Symbol::intern_bytes(next.bytes(), next.encoding())))
    }
    def "to_proc" (recv) {
        Ok(symbol_to_proc(recv_sym(recv)))
    }

    // ---- rows ruby OWNS on this class while the body lives on an ancestor.
    // Each calls the very row it would otherwise have inherited, so `.owner`
    // and `instance_methods(false)` agree and there is still only one body.
    def "==="(recv, _other) { inherited_row!(kernel, "===", recv, __args, None) }
}

/// The symbol a changed name spells.
fn reintern(name: Result<RubyValue, crate::Signal>) -> Result<RubyValue, crate::Signal> {
    let RubyValue::Str(name) = name? else {
        unreachable!("a String row changes a name into a String")
    };
    let name = name.lock();
    Ok(RubyValue::Symbol(Symbol::intern_bytes(name.bytes(), name.encoding())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(s: &str) -> RubyValue {
        RubyValue::Symbol(Symbol::intern(s))
    }

    /// The `ruby_class!`-generated instance methods are reachable only through
    /// the dispatch table (their Rust fn names are mangled), so the tests call
    /// them the way real dispatch does -- through Symbol's registered lookup.
    fn imethod(name: &str) -> crate::builtins::BuiltinMethodFn {
        let tbl = crate::builtins::registered_table(zeo_abi::SYMBOL_CLASS)
            .expect("Symbol is a registered builtin table")
            .instance
            .as_ref()
            .expect("Symbol has instance methods");
        (tbl.lookup)(name).unwrap_or_else(|| panic!("Symbol#{name} is defined"))
    }

    #[test]
    fn reflection_rows_match_the_oracle() {
        let r = imethod("inspect")(&sym("he"), &[], None).unwrap();
        assert_eq!(r.to_display_string(), ":he");
        let r = imethod("length")(&sym("hello"), &[], None).unwrap();
        assert!(matches!(r, RubyValue::Int(5)));
        let r = imethod("<=>")(&sym("b"), &[sym("a")], None).unwrap();
        assert!(matches!(r, RubyValue::Int(1)));
        let r = imethod("upcase")(&sym("he"), &[], None).unwrap();
        assert_eq!(r.inspect_string(), ":HE");
        let r = imethod("succ")(&sym("a"), &[], None).unwrap();
        assert_eq!(r.inspect_string(), ":b");
    }

    #[test]
    fn inspect_quotes_only_non_bare_names() {
        // Bare: identifiers, constants, sigils, suffixed methods, operators,
        // and any non-ASCII characters (letters or symbols like an emoji).
        for bare in [
            "abc", "Foo", "_x9", "@iv", "@@cv", "$g", "foo?", "baz=", "+", "<=>", "[]=", "`",
            "café", "λ", "😀",
        ] {
            assert!(!needs_quoting(bare), "{bare:?} should print bare");
            assert_eq!(inspect_name(bare), format!(":{bare}"));
        }
        // Quoted: spaces, leading digit, empty, embedded suffix char, bare sigil.
        for q in ["a b", "1x", "", "foo?bar", "@"] {
            assert!(needs_quoting(q), "{q:?} should quote");
        }
        assert_eq!(inspect_name("a b"), ":\"a b\"");
        assert_eq!(inspect_name(""), ":\"\"");
        assert_eq!(inspect_key(Symbol::intern("normal")), "normal");
        assert_eq!(inspect_key(Symbol::intern("k space")), "\"k space\"");
    }

    #[test]
    fn to_proc_dispatches_the_named_method() {
        let p = symbol_to_proc(Symbol::intern("length"));
        let RubyValue::Proc(p) = p else { panic!() };
        let s = RubyValue::Str(crate::string_new("abc".to_string()));
        let r = p.call(&[s]).unwrap();
        assert!(matches!(r, RubyValue::Int(3)));
    }
}
