//! What `ruby.h` itself does to an extension, against ruby's recorded answer.
//!
//! Every fact here is one the header decides rather than a function call: an
//! operator is its own character code, `rb_enc_name` reads a struct, an
//! Integer past `FIXNUM_MAX` takes the Bignum branch. zeo compiles
//! extensions against MRI's headers, so a wrong answer is a crash inside the
//! extension, with no zeo frame to say why. The gems that found each one are
//! named beside it.

use std::path::Path;

use crate::support::{compile_link_run, extension_dir, have};

const RUBY_H_C: &str = r#"#include <ruby.h>
#include <ruby/encoding.h>

/* date: `rb_funcall(x, '+', 1, y)`. */
static VALUE add(VALUE self, VALUE a, VALUE b) { return rb_funcall(a, '+', 1, b); }
static VALUE less(VALUE self, VALUE a, VALUE b) { return rb_funcall(a, '<', 1, b); }
static VALUE operator_is_its_character(VALUE self) {
    return rb_intern("+") == '+' && rb_intern("%") == '%' ? Qtrue : Qfalse;
}

/* zlib: an Integer the header has to classify. */
static VALUE kind(VALUE self, VALUE v) {
    if (FIXNUM_P(v)) return rb_str_new_cstr("fixnum");
    if (RB_TYPE_P(v, T_BIGNUM)) return rb_str_new_cstr("bignum");
    return rb_str_new_cstr("other");
}

/* erb: these are inline reads of the encoding struct. */
static VALUE encoding(VALUE self, VALUE str) {
    rb_encoding *enc = rb_enc_get(str);
    return rb_ary_new_from_args(4,
        rb_str_new_cstr(rb_enc_name(enc)),
        INT2NUM(rb_enc_mbminlen(enc)),
        rb_enc_asciicompat(enc) ? Qtrue : Qfalse,
        rb_enc_isspace(' ', enc) ? Qtrue : Qfalse);
}

/* zlib: a rescue with no handler swallows the exception. */
static VALUE fail(VALUE unused) { rb_raise(rb_eRuntimeError, "swallowed"); }
static VALUE rescue_nothing(VALUE self) { return rb_rescue(fail, Qnil, NULL, Qnil); }

/* date and zlib: an instance variable ruby cannot see. */
static VALUE hide(VALUE self, VALUE v) {
    rb_iv_set(self, "hidden", v);
    return rb_iv_get(self, "hidden");
}

/* psych: a protected block may leave by `return` rather than by raising. */
static VALUE yield(VALUE v) { return rb_yield(v); }
static VALUE protect(VALUE self) {
    int state = 0;
    VALUE out = rb_protect(yield, INT2FIX(1), &state);
    if (state) rb_jump_tag(state);
    return out;
}

/* stringio: `new` is the extension's own, and constructs through this. */
static VALUE thing_new(int argc, VALUE *argv, VALUE klass) {
    return rb_class_new_instance(argc, argv, klass);
}
static VALUE thing_initialize(VALUE self, VALUE v) { rb_iv_set(self, "@v", v); return self; }

/* rbs and stringio: keywords, through `ruby.h`'s own parser and the runtime's. */
static VALUE scan(int argc, VALUE *argv, VALUE self) {
    VALUE a, b, rest, last, opts, block;
    int n = rb_scan_args(argc, argv, "11*1:&", &a, &b, &rest, &last, &opts, &block);
    return rb_ary_new_from_args(7, INT2NUM(n), a, b, rest, last, opts, rb_obj_class(block));
}
static VALUE scan_called(int argc, VALUE *argv, VALUE self) {
    VALUE a, b, rest, last, opts, block;
    int n = (rb_scan_args)(argc, argv, "11*1:&", &a, &b, &rest, &last, &opts, &block);
    return rb_ary_new_from_args(7, INT2NUM(n), a, b, rest, last, opts, rb_obj_class(block));
}
static VALUE pass_keywords(int argc, VALUE *argv, VALUE self) {
    return rb_funcallv_kw(argv[0], rb_intern("call"), argc - 1, argv + 1, RB_PASS_KEYWORDS);
}
static VALUE pass_called(int argc, VALUE *argv, VALUE self) {
    return rb_funcallv_kw(argv[0], rb_intern("call"), argc - 1, argv + 1, RB_PASS_CALLED_KEYWORDS);
}
static VALUE pass_plain(int argc, VALUE *argv, VALUE self) {
    return rb_funcallv(argv[0], rb_intern("call"), argc - 1, argv + 1);
}

/* bigdecimal: named keywords, and how many of them were given. */
static VALUE named(int argc, VALUE *argv, VALUE self) {
    static ID ids[2];
    VALUE opts, got[2];
    int n;
    if (!ids[0]) { ids[0] = rb_intern("must"); ids[1] = rb_intern("may"); }
    rb_scan_args(argc, argv, "0:", &opts);
    n = rb_get_kwargs(opts, ids, 1, 1, got);
    return rb_ary_new_from_args(3, INT2NUM(n), got[0], got[1] == Qundef ? ID2SYM(rb_intern("absent")) : got[1]);
}
static VALUE named_rest(VALUE self, VALUE opts) {
    ID id = rb_intern("may");
    VALUE got = Qnil;
    int n = rb_get_kwargs(opts, &id, 0, -2, &got);
    return rb_ary_new_from_args(3, INT2NUM(n), got == Qundef ? Qnil : got, opts);
}

/* bigdecimal: a data object of no class at all, made before its own exists. */
static const rb_data_type_t hidden_type = { "hidden", { NULL, RUBY_DEFAULT_FREE, NULL }, NULL, NULL, 0 };
static VALUE hidden_data(VALUE self) {
    int *n, *back;
    VALUE obj = TypedData_Make_Struct(0, int, &hidden_type, n);
    *n = 42;
    TypedData_Get_Struct(obj, int, &hidden_type, back);
    return INT2NUM(*back);
}

static VALUE shout(VALUE self, VALUE s) { return rb_funcall(s, rb_intern("upcase"), 0); }

void Init_ruby_h(void) {
    VALUE mod = rb_define_module("RubyH");
    rb_define_singleton_method(mod, "add", add, 2);
    rb_define_singleton_method(mod, "less", less, 2);
    rb_define_singleton_method(mod, "operator_is_its_character", operator_is_its_character, 0);
    rb_define_singleton_method(mod, "kind", kind, 1);
    rb_define_singleton_method(mod, "encoding", encoding, 1);
    rb_define_singleton_method(mod, "rescue_nothing", rescue_nothing, 0);
    rb_define_singleton_method(mod, "hide", hide, 1);
    rb_define_singleton_method(mod, "protect", protect, 0);

    rb_define_singleton_method(mod, "scan", scan, -1);
    rb_define_singleton_method(mod, "scan_called", scan_called, -1);
    rb_define_singleton_method(mod, "pass_keywords", pass_keywords, -1);
    rb_define_singleton_method(mod, "pass_called", pass_called, -1);
    rb_define_singleton_method(mod, "pass_plain", pass_plain, -1);

    rb_define_singleton_method(mod, "named", named, -1);
    rb_define_singleton_method(mod, "named_rest", named_rest, 1);
    rb_define_singleton_method(mod, "hidden_data", hidden_data, 0);

    VALUE thing = rb_define_class_under(mod, "Thing", rb_cObject);
    rb_define_singleton_method(thing, "new", thing_new, -1);
    rb_define_method(thing, "initialize", thing_initialize, 1);

    /* erb: `ERB::Util` includes a module only the extension names. */
    rb_define_module_function(rb_define_module_under(mod, "Escape"), "shout", shout, 1);
}
"#;

const PROGRAM: &str = r#"require "ruby_h"

p RubyH.add(2, 3), RubyH.add("a", "b"), RubyH.less(1, 2), RubyH.operator_is_its_character
p [1, 2**61, 2**62, -2**62 - 1, 2**80, 1.5].map { |n| RubyH.kind(n) }
p RubyH.encoding("a"), RubyH.encoding("a".b), RubyH.encoding("a".encode("UTF-16LE"))
p RubyH.rescue_nothing
p RubyH.hide(7), RubyH.instance_variables

def early = RubyH.protect { return :returned }
p early
p RubyH.protect { |v| v + 1 }
p((RubyH.protect { raise "kept" } rescue $!.message))
p [1, 2].each { |x| RubyH.protect { break } }

p RubyH::Thing.new(3).instance_variable_get(:@v)

module Util
  include RubyH::Escape
  module_function :shout
end
p Util.shout("hi")

[:scan, :scan_called].each do |scan|
  p RubyH.send(scan, 1, 2)
  p RubyH.send(scan, 1, 2, 3, 4, 5, k: 6) { }
  p RubyH.send(scan, 1, { k: 6 })
  p((RubyH.send(scan, 1) rescue $!))
  p((RubyH.send(scan, 1, k: 2) rescue $!))
end

class Sees
  def call(*args, **opts) = [args, opts]
end
sees = Sees.new
[:pass_keywords, :pass_called, :pass_plain].each do |pass|
  p RubyH.send(pass, sees, 1, k: 2), RubyH.send(pass, sees, 1, { k: 2 }), RubyH.send(pass, sees, {})
end

p RubyH.named(must: 1), RubyH.named(must: 1, may: nil)
p((RubyH.named(may: 2) rescue $!), (RubyH.named(must: 1, x: 1, y: 2) rescue $!))
p RubyH.named_rest({ may: 1, x: 2 }), RubyH.named_rest({ x: 2 })
p RubyH.hidden_data
"#;

/// ruby 4.0.6's answer.
const ANSWER: &str = r#"5
"ab"
true
true
["fixnum", "fixnum", "bignum", "bignum", "bignum", "other"]
["UTF-8", 1, true, true]
["ASCII-8BIT", 1, true, true]
["UTF-16LE", 2, false, true]
nil
7
[]
:returned
2
"kept"
[1, 2]
3
"HI"
[2, 1, nil, [], 2, nil, NilClass]
[5, 1, 2, [3, 4], 5, {k: 6}, Proc]
[2, 1, nil, [], {k: 6}, nil, NilClass]
#<ArgumentError: wrong number of arguments (given 1, expected 2+)>
#<ArgumentError: wrong number of arguments (given 1, expected 2+)>
[2, 1, nil, [], 2, nil, NilClass]
[5, 1, 2, [3, 4], 5, {k: 6}, Proc]
[2, 1, nil, [], {k: 6}, nil, NilClass]
#<ArgumentError: wrong number of arguments (given 1, expected 2+)>
#<ArgumentError: wrong number of arguments (given 1, expected 2+)>
[[1], {k: 2}]
[[1], {k: 2}]
[[], {}]
[[1], {k: 2}]
[[1, {k: 2}], {}]
[[{}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[{}], {}]
[1, 1, :absent]
[2, 1, nil]
#<ArgumentError: missing keyword: :must>
#<ArgumentError: unknown keywords: :x, :y>
[1, 1, {x: 2}]
[0, nil, {x: 2}]
42
"#;

#[test]
fn an_extension_reads_what_ruby_h_promises() {
    if !have("cc") {
        eprintln!("skipping: this machine has no `cc`");
        return;
    }
    let dir = extension_dir("ruby-h", "ruby_h", RUBY_H_C);
    let zeo = crate::zeo_bin::zeo_cli().unwrap_or_else(|e| panic!("{e}"));
    zeo::cext::configure(&zeo, &dir, Path::new("extconf.rb"), &[])
        .unwrap_or_else(|e| panic!("{e}"));
    zeo::cext::build_extension(&dir, 4).unwrap_or_else(|e| panic!("{e}"));

    let opts = zeo::CompileOptions {
        load_roots: vec![dir],
        ..Default::default()
    };
    let out = compile_link_run(PROGRAM, &opts, &[], &[]);
    assert_eq!(out.stdout, ANSWER, "stderr: {}", out.stderr);
}
