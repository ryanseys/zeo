//! Which of a core class's names are one method in CRuby.
//!
//! `Method#original_name`, `#inspect` and `#==` all report it, and a
//! `ruby_class!` table cannot: two names over one Rust body are sometimes two
//! C functions (`Integer#ord` and `#to_i`), and two bodies here are sometimes
//! one function there (`Array#replace` and `#initialize_copy`). So the pairs
//! are written down, read off ruby 4.1.0 by asking every core class which of
//! its methods are `==`. `core/method/core_aliases_are_one_method.rb` holds
//! this file to that answer.

use crate::method_meta::MethodKind;
use zeo_abi::*;

/// The method CRuby aliased `name` from with `rb_define_alias`, which is what
/// makes `[].method(:append).original_name` answer `:push`.
pub(crate) fn alias_of(
    owner: ClassId,
    kind: MethodKind,
    name: &'static str,
) -> Option<&'static str> {
    Some(match kind {
        MethodKind::Instance => match (owner, name) {
            (ARRAY_CLASS, "append") => "push",
            (ARRAY_CLASS, "prepend") => "unshift",
            (ARRAY_CLASS, "to_s") => "inspect",
            (DATA_CLASS, "to_s") => "inspect",
            (ENCODING_CLASS, "to_s") => "name",
            (SYMBOL_CLASS, "name") => "to_s",
            (LAZY_CLASS, "force") => "to_a",
            (TRUE_CLASS | FALSE_CLASS, "inspect") => "to_s",
            (FIBER_CLASS, "inspect") => "to_s",
            (FLOAT_CLASS, "inspect") => "to_s",
            (FLOAT_CLASS, "magnitude") => "abs",
            (HASH_CLASS, "to_s") => "inspect",
            (IO_CLASS, "to_i") => "fileno",
            (INTEGER_CLASS, "inspect") => "to_s",
            (INTEGER_CLASS, "magnitude") => "abs",
            (KERNEL_CLASS, "yield_self") => "then",
            (MATCH_DATA_CLASS, "deconstruct") => "captures",
            (MODULE_CLASS, "inspect") => "to_s",
            (NUMERIC_CLASS, "conj") => "conjugate",
            (NUMERIC_CLASS, "imag") => "imaginary",
            (PATHNAME_CLASS, "/") => "+",
            (PATHNAME_CLASS, "===" | "eql?") => "==",
            (PATHNAME_CLASS, "delete") => "unlink",
            (PATHNAME_CLASS, "to_path") => "to_s",
            (PROC_CLASS, "inspect") => "to_s",
            (RACTOR_CLASS, "<<") => "send",
            (RACTOR_CLASS, "recv") => "receive",
            (RACTOR_CLASS, "to_s") => "inspect",
            (RACTOR_PORT_CLASS, "<<") => "send",
            (SET_CLASS, "+" | "union") => "|",
            (SET_CLASS, "<") => "proper_subset?",
            (SET_CLASS, "<<") => "add",
            (SET_CLASS, "<=") => "subset?",
            (SET_CLASS, "===" | "member?") => "include?",
            (SET_CLASS, ">") => "proper_superset?",
            (SET_CLASS, ">=") => "superset?",
            (SET_CLASS, "difference") => "-",
            (SET_CLASS, "eql?") => "==",
            (SET_CLASS, "filter!") => "select!",
            (SET_CLASS, "intersection") => "&",
            (SET_CLASS, "length") => "size",
            (SET_CLASS, "map!") => "collect!",
            (SET_CLASS, "to_s") => "inspect",
            (SIGNAL_EXCEPTION_CLASS, "signm") => "message",
            (STRING_CLASS, "dedup") => "-@",
            (STRUCT_CLASS, "to_s") => "inspect",
            (SYMBOL_CLASS, "id2name") => "to_s",
            (SYMBOL_CLASS, "intern") => "to_sym",
            (THREAD_CLASS, "inspect") => "to_s",
            (QUEUE_CLASS, "<<" | "enq") => "push",
            (QUEUE_CLASS, "deq" | "shift") => "pop",
            (QUEUE_CLASS, "size") => "length",
            (SIZED_QUEUE_CLASS, "<<" | "enq") => "push",
            (SIZED_QUEUE_CLASS, "deq" | "shift") => "pop",
            (TIME_CLASS, "iso8601") => "xmlschema",
            (LAZY_CLASS, n) => eager_name(n)?,
            _ => return None,
        },
        MethodKind::Singleton => match (owner, name) {
            (DIR_CLASS, "delete" | "unlink") => "rmdir",
            (MARSHAL_MODULE, "restore") => "load",
            (PATHNAME_CLASS, "pwd") => "getwd",
            (PROCESS_GID_MODULE, "eid=") => "grant_privilege",
            (PROCESS_UID_MODULE, "eid=") => "grant_privilege",
            (RACTOR_CLASS, "recv") => "receive",
            (TIME_CLASS, "gm") => "utc",
            (TIME_CLASS, "mktime") => "local",
            _ => return None,
        },
    })
}

/// The first name of the C function CRuby defines `name` over a second time.
/// Unlike an alias, each of these is its own `original_name`: `map` and
/// `collect` are equal and neither came from the other.
fn twin_of(owner: ClassId, kind: MethodKind, name: &str) -> Option<&'static str> {
    Some(match kind {
        MethodKind::Instance => match (owner, name) {
            (FALSE_CLASS | NIL_CLASS, "|") => "^",
            (WEAKMAP_CLASS, "include?" | "member?") => "key?",
            (WEAKMAP_CLASS, "each_pair") => "each",
            (WEAKMAP_CLASS, "length") => "size",
            (ARRAY_CLASS, "slice") => "[]",
            (ARRAY_CLASS, "map") => "collect",
            (ARRAY_CLASS, "map!") => "collect!",
            (ARRAY_CLASS, "find") => "detect",
            (ARRAY_CLASS, "select") => "filter",
            (ARRAY_CLASS, "select!") => "filter!",
            (ARRAY_CLASS, "index") => "find_index",
            (ARRAY_CLASS, "replace") => "initialize_copy",
            (ARRAY_CLASS, "size") => "length",
            (BASIC_OBJECT_CLASS, "equal?") => "==",
            (BASIC_OBJECT_CLASS, "singleton_method_removed" | "singleton_method_undefined") => {
                "singleton_method_added"
            }
            (COMPLEX_CLASS, "quo") => "/",
            (COMPLEX_CLASS, "magnitude") => "abs",
            (COMPLEX_CLASS, "arg" | "phase") => "angle",
            (COMPLEX_CLASS, "conjugate") => "conj",
            (COMPLEX_CLASS, "imaginary") => "imag",
            (COMPLEX_CLASS, "rectangular") => "rect",
            (DIR_CLASS, "to_path") => "path",
            (DIR_CLASS, "tell") => "pos",
            (ENUMERABLE_CLASS, "map") => "collect",
            (ENUMERABLE_CLASS, "flat_map") => "collect_concat",
            (ENUMERABLE_CLASS, "find") => "detect",
            (ENUMERABLE_CLASS, "to_a") => "entries",
            (ENUMERABLE_CLASS, "find_all" | "select") => "filter",
            (ENUMERABLE_CLASS, "member?") => "include?",
            (ENUMERABLE_CLASS, "reduce") => "inject",
            (ENUMERATOR_CLASS, "with_object") => "each_with_object",
            (ENUMERATOR_ARITHMETIC_SEQUENCE_CLASS, "===" | "eql?") => "==",
            (LAZY_CLASS, "chunk_while" | "slice_after" | "slice_before" | "slice_when") => "chunk",
            (LAZY_CLASS, "map") => "collect",
            (LAZY_CLASS, "flat_map") => "collect_concat",
            (LAZY_CLASS, "to_enum") => "enum_for",
            (LAZY_CLASS, "find_all" | "select") => "filter",
            (FILE_TEST_MODULE, "zero?") => "empty?",
            (FLOAT_CLASS, "modulo") => "%",
            (FLOAT_CLASS, "===") => "==",
            (FLOAT_CLASS, "arg" | "phase") => "angle",
            (FLOAT_CLASS, "quo") => "fdiv",
            (FLOAT_CLASS, "to_int") => "to_i",
            (HASH_CLASS, "store") => "[]=",
            (HASH_CLASS, "each_pair") => "each",
            (HASH_CLASS, "select") => "filter",
            (HASH_CLASS, "select!") => "filter!",
            (HASH_CLASS, "include?" | "key?" | "member?") => "has_key?",
            (HASH_CLASS, "value?") => "has_value?",
            (HASH_CLASS, "replace") => "initialize_copy",
            (HASH_CLASS, "size") => "length",
            (HASH_CLASS, "update") => "merge!",
            (IO_CLASS, "each_line") => "each",
            (IO_CLASS, "eof?") => "eof",
            (IO_CLASS, "tty?") => "isatty",
            (IO_CLASS, "to_path") => "path",
            (IO_CLASS, "tell") => "pos",
            (INTEGER_CLASS, "modulo") => "%",
            (INTEGER_CLASS, "===") => "==",
            (INTEGER_CLASS, "succ") => "next",
            (KERNEL_CLASS, "to_enum") => "enum_for",
            (KERNEL_CLASS, "raise") => "fail",
            (KERNEL_CLASS, "sprintf") => "format",
            (KERNEL_CLASS, "kind_of?") => "is_a?",
            (MATCH_DATA_CLASS, "eql?") => "==",
            (MATCH_DATA_CLASS, "size") => "length",
            (METHOD_CLASS, "eql?") => "==",
            (METHOD_CLASS, "[]" | "call") => "===",
            (METHOD_CLASS, "to_s") => "inspect",
            (MODULE_CLASS, "module_eval") => "class_eval",
            (MODULE_CLASS, "module_exec") => "class_exec",
            (
                MODULE_CLASS,
                "extended" | "included" | "method_added" | "method_removed" | "method_undefined"
                | "prepended",
            ) => "const_added",
            (NUMERIC_CLASS, "modulo") => "%",
            (NUMERIC_CLASS, "magnitude") => "abs",
            (NUMERIC_CLASS, "arg" | "phase") => "angle",
            (NUMERIC_CLASS, "rectangular") => "rect",
            (PROC_CLASS, "eql?") => "==",
            (PROC_CLASS, "[]" | "call" | "yield") => "===",
            (PROCESS_CLASS, "waitpid") => "wait",
            (PROCESS_CLASS, "waitpid2") => "wait2",
            (
                RACTOR_MOVED_OBJECT_CLASS,
                "!=" | "==" | "__id__" | "__send__" | "equal?" | "instance_eval" | "instance_exec"
                | "method_missing",
            ) => "!",
            (RANDOM_FORMATTER_MODULE, "random_number") => "rand",
            (RANGE_CLASS, "to_a") => "entries",
            (RANGE_CLASS, "member?") => "include?",
            (RATIONAL_CLASS, "quo") => "/",
            (RATIONAL_CLASS, "magnitude") => "abs",
            (REGEXP_CLASS, "eql?") => "==",
            (STRING_CLASS, "===") => "==",
            (STRING_CLASS, "slice") => "[]",
            (STRING_CLASS, "replace") => "initialize_copy",
            (STRING_CLASS, "to_sym") => "intern",
            (STRING_CLASS, "size") => "length",
            (STRING_CLASS, "succ") => "next",
            (STRING_CLASS, "succ!") => "next!",
            (STRING_CLASS, "to_str") => "to_s",
            (STRUCT_CLASS, "to_a" | "values") => "deconstruct",
            (STRUCT_CLASS, "select") => "filter",
            (STRUCT_CLASS, "size") => "length",
            (SYMBOL_CLASS, "===") => "==",
            (SYMBOL_CLASS, "slice") => "[]",
            (SYMBOL_CLASS, "size") => "length",
            (SYMBOL_CLASS, "succ") => "next",
            (THREAD_CLASS, "kill" | "terminate") => "exit",
            (TIME_CLASS, "ctime") => "asctime",
            (TIME_CLASS, "mday") => "day",
            (TIME_CLASS, "isdst") => "dst?",
            (TIME_CLASS, "getutc") => "getgm",
            (TIME_CLASS, "utc?") => "gmt?",
            (TIME_CLASS, "gmtoff" | "utc_offset") => "gmt_offset",
            (TIME_CLASS, "utc") => "gmtime",
            (TIME_CLASS, "month") => "mon",
            (TIME_CLASS, "tv_nsec") => "nsec",
            (TIME_CLASS, "tv_sec") => "to_i",
            (TIME_CLASS, "usec") => "tv_usec",
            (UNBOUND_METHOD_CLASS, "eql?") => "==",
            (UNBOUND_METHOD_CLASS, "to_s") => "inspect",
            _ => return None,
        },
        MethodKind::Singleton => match (owner, name) {
            (DIR_CLASS, "delete" | "unlink") => "rmdir",
            (COMPLEX_CLASS, "rectangular") => "rect",
            (DIR_CLASS, "pwd") => "getwd",
            (FILE_CLASS, "unlink") => "delete",
            (FILE_CLASS, "zero?") => "empty?",
            (FILE_CLASS, "fnmatch?") => "fnmatch",
            (FILE_TEST_MODULE, "zero?") => "empty?",
            (KERNEL_CLASS, "raise") => "fail",
            (KERNEL_CLASS, "sprintf") => "format",
            (PROCESS_CLASS, "waitpid") => "wait",
            (PROCESS_CLASS, "waitpid2") => "wait2",
            (PROCESS_TMS_CLASS, "new") => "[]",
            (REGEXP_CLASS, "quote") => "escape",
            (THREAD_CLASS, "start") => "fork",
            _ => return None,
        },
    })
}

/// One owner and name for every spelling of a core method.
pub(crate) fn canonical(
    owner: ClassId,
    kind: MethodKind,
    name: &'static str,
) -> (ClassId, &'static str) {
    // `Enumerator::Lazy` keeps Enumerable's own methods under a prefix, then
    // writes its own over the plain names.
    if let (LAZY_CLASS, Some(eager)) = (owner, eager_name(name)) {
        return canonical(ENUMERABLE_CLASS, kind, eager);
    }
    let name = alias_of(owner, kind, name).unwrap_or(name);
    (owner, twin_of(owner, kind, name).unwrap_or(name))
}

/// The method behind a Lazy `_enumerable_*` alias, which is the inherited one
/// and not Lazy's own of the same name.
fn eager_name(name: &'static str) -> Option<&'static str> {
    name.strip_prefix("_enumerable_")
}
