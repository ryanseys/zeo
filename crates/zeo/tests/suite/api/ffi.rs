#[test]
fn external_gem_store_resolves_pure_ruby_and_excludes_native() {
    // `--gem-path` + `--lockfile` against a self-contained fixture
    // store (tests/fixtures/gem_store/store). Covers all three provider
    // paths: a pure-Ruby gem resolves and compiles; a gem shipping its C as
    // SOURCE is compiled from it; a precompiled-platform-only gem is
    // excluded, with a reason recorded in the disclosure report.
    let store = crate::support::gem_store("ffi");
    let report = std::env::temp_dir().join(format!("zeo-store-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&report);
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        gem_report: Some(report.clone()),
        ..Default::default()
    };
    zeo::check_program_with("require \"purelib\"\nputs Purelib::VERSION\n", &opts)
        .expect("a pure-Ruby store gem resolves and compiles");
    let json = std::fs::read_to_string(&report).unwrap();
    let _ = std::fs::remove_file(&report);
    assert!(
        json.contains(r#""purelib": {"by": "bundled-gem""#),
        "{json}"
    );
    assert!(
        json.contains(r#""precompiled": {"by": null, "excluded": "precompiled-platform-gem""#),
        "{json}"
    );
}

/// A gem that ships its C as SOURCE is COMPILED, loaded and called.
///
/// The whole path in one test: the gemspec's `extensions` names an
/// `extconf.rb`, zeo runs it, mkmf writes a Makefile, zeo compiles and links
/// without `make`, and the program dlopens the result and calls a method
/// `Init_nativelib` defined. Nothing short of running it proves the last
/// three steps.
#[test]
fn a_store_gem_shipping_c_source_is_compiled_and_loaded() {
    if std::process::Command::new("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let store = crate::support::gem_store("ffi");
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        ..Default::default()
    };
    let out = crate::support::compile_link_run(
        "require \"nativelib\"\np Nativelib::BUILT\nputs Nativelib.greet\n",
        &opts,
        &[],
        &[],
    );
    assert_eq!(out.stdout, "true\nhello from C\n", "stderr: {}", out.stderr);
}

/// oj's shape: the C requires a library and reads its class, and no Ruby in
/// the program names either. A library with a Ruby half (`date`) and one
/// without (`base64`) take different routes into the binary.
#[test]
fn a_library_only_the_c_requires_is_compiled_in() {
    if !crate::support::have("cc") {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let store = crate::support::gem_store("ffi");
    std::fs::write(
        store.join("gems/nativelib-1.0.0/ext/nativelib/nativelib.c"),
        r#"#include <ruby.h>
static VALUE load(const char *feature, const char *name) {
    rb_require(feature);
    return rb_const_get(rb_cObject, rb_intern(name));
}
void Init_nativelib(void) {
    VALUE mod = rb_define_module("Nativelib");
    rb_require("date");
    rb_require ( "base64" );
    rb_const_set(mod, rb_intern("FOUND"),
        rb_ary_new_from_args(2, load("date", "Date"), load("base64", "Base64")));
}
"#,
    )
    .expect("write the C");
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        ..Default::default()
    };
    let out = crate::support::compile_link_run(
        "require \"nativelib\"\nday, base = Nativelib::FOUND\n\
         p day.new(2020, 2, 29).next_year.to_s, base.strict_encode64(\"zeo\")\n",
        &opts,
        &[],
        &[],
    );
    assert_eq!(
        out.stdout, "\"2021-02-28\"\n\"emVv\"\n",
        "stderr: {}",
        out.stderr
    );
}

/// Builds the fixture gem with `c` as its C and runs `program` against it.
fn run_with_native_c(c: &str, program: &str, edit: impl FnOnce(&std::path::Path)) -> String {
    let store = crate::support::gem_store("ffi");
    std::fs::write(
        store.join("gems/nativelib-1.0.0/ext/nativelib/nativelib.c"),
        c,
    )
    .expect("write the C");
    edit(&store);
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        ..Default::default()
    };
    let out = crate::support::compile_link_run(program, &opts, &[], &[]);
    assert!(out.stderr.is_empty(), "stderr: {}", out.stderr);
    out.stdout
}

/// bigdecimal's shape: only the C says what a class descends from, and the
/// Ruby reopens it bare, then with the superclass written out. Digest's:
/// a parent that exists nowhere but in the C.
#[test]
fn a_class_ruby_reopens_keeps_the_superclass_c_gave_it() {
    if !crate::support::have("cc") {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let out = run_with_native_c(
        r#"#include <ruby.h>
static VALUE hello(VALUE self) { return rb_str_new_cstr("from C"); }
void Init_nativelib(void) {
    VALUE mod = rb_define_module("Nativelib");
    VALUE base = rb_define_class_under(mod, "Base", rb_cObject);
    rb_define_class("NativeCount", rb_cNumeric);
    rb_define_singleton_method(base, "hello", hello, 0);
    rb_define_class_under(mod, "Leaf", base);
}
"#,
        r#"require "nativelib"
class NativeCount
  def twice = 2
end
class NativeCount < Numeric
end
module Nativelib
  class Leaf
    def shout = "leaf"
  end
end
class Nativelib::Base
  def self.late = "late"
end
p NativeCount.superclass, NativeCount.new.twice, NativeCount.new.integer?
p Nativelib::Leaf.superclass, Nativelib::Leaf.new.shout
p Nativelib::Leaf.hello, Nativelib::Leaf.late
"#,
        |_| {},
    );
    assert_eq!(
        out,
        "Numeric\n2\nfalse\nNativelib::Base\n\"leaf\"\n\"from C\"\n\"late\"\n"
    );
}

/// digest's shape: one gem, several extensions, and the name of the second
/// is built at run time.
#[test]
fn a_second_extension_loads_by_a_computed_name() {
    if !crate::support::have("cc") {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let out = run_with_native_c(
        "#include <ruby.h>\nvoid Init_nativelib(void) { rb_define_module(\"Nativelib\"); }\n",
        r#"require "nativelib"
p defined?(Nativelib::EXTRA)
name = %w[native extra].join("lib/")
p require(name), Nativelib::EXTRA, require(name)
"#,
        |store| {
            let ext = store.join("gems/nativelib-1.0.0/ext/extra");
            std::fs::create_dir_all(&ext).expect("create the second extension");
            std::fs::write(
                ext.join("extconf.rb"),
                "require \"mkmf\"\ncreate_makefile(\"nativelib/extra\")\n",
            )
            .expect("write its extconf");
            std::fs::write(
                ext.join("extra.c"),
                "#include <ruby.h>\nvoid Init_extra(void) {\n    \
                 rb_const_set(rb_define_module(\"Nativelib\"), rb_intern(\"EXTRA\"), INT2FIX(7));\n}\n",
            )
            .expect("write its C");
            let spec = store.join("specifications/nativelib-1.0.0.gemspec");
            let text = std::fs::read_to_string(&spec).expect("read the gemspec");
            std::fs::write(
                &spec,
                text.replace(
                    "[\"ext/nativelib/extconf.rb\".freeze]",
                    "[\"ext/nativelib/extconf.rb\".freeze, \"ext/extra/extconf.rb\".freeze]",
                ),
            )
            .expect("write the gemspec");
        },
    );
    assert_eq!(out, "nil\ntrue\n7\nfalse\n");
}

/// What a C half asks of the objects and constants it shares with Ruby:
/// - a constant behind a pending `autoload` loads its file;
/// - a class it defines over such an `autoload` reopens the file's class;
/// - its own objects carry `T_DATA`;
/// - bytes it wrote through `RSTRING_PTR` survive `rb_str_resize`;
/// - an allocator's raise reaches the first `rescue`, twice over.
#[test]
fn the_c_api_agrees_with_ruby_on_shared_constants_and_objects() {
    if !crate::support::have("cc") {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let out = run_with_native_c(
        r#"#include <ruby.h>
#include <string.h>
static VALUE mod;
static const rb_data_type_t box_type = { "box", { 0, 0, 0 }, 0, 0, 0 };
static VALUE read_late(VALUE self) { return rb_const_get(mod, rb_intern("Late")); }
static VALUE reopen(VALUE self) {
    return rb_define_class_under(mod, "Later", rb_cObject);
}
static VALUE box_alloc(VALUE klass) { return TypedData_Wrap_Struct(klass, &box_type, &mod); }
static VALUE is_data(VALUE self, VALUE v) { return RB_TYPE_P(v, T_DATA) ? Qtrue : Qfalse; }
static VALUE cut(VALUE self) {
    VALUE s = rb_str_new(NULL, 32);
    strcpy(RSTRING_PTR(s), "short");
    rb_str_resize(s, (long)strlen(RSTRING_PTR(s)));
    return s;
}
static VALUE refuse(VALUE klass) { rb_raise(rb_eNotImpError, "abstract"); }
void Init_nativelib(void) {
    mod = rb_define_module("Nativelib");
    rb_define_singleton_method(mod, "read_late", read_late, 0);
    rb_define_singleton_method(mod, "reopen", reopen, 0);
    rb_define_singleton_method(mod, "data?", is_data, 1);
    rb_define_singleton_method(mod, "cut", cut, 0);
    rb_define_alloc_func(rb_define_class_under(mod, "Box", rb_cObject), box_alloc);
    rb_define_alloc_func(rb_define_class_under(mod, "Abstract", rb_cObject), refuse);
}
"#,
        r#"require "nativelib"
module Nativelib
  autoload :Late, "nativelib/late"
  autoload :Later, "nativelib/later"
end
p Nativelib.read_late, Nativelib.reopen.superclass
p Nativelib.data?(Nativelib::Box.new), Nativelib.data?(Object.new)
p Nativelib.cut
2.times do
  begin
    Nativelib::Abstract.new
  rescue NotImplementedError => e
    p e.message
  end
  begin
    Nativelib::Abstract.allocate
  rescue NotImplementedError => e
    p e.message
  end
end
"#,
        |store| {
            let lib = store.join("gems/nativelib-1.0.0/lib/nativelib");
            std::fs::create_dir_all(&lib).expect("create the gem's lib");
            std::fs::write(
                lib.join("late.rb"),
                "module Nativelib\n  Late = :late\nend\n",
            )
            .expect("write late.rb");
            std::fs::write(
                lib.join("later.rb"),
                "module Nativelib\n  class Later < String\n  end\nend\n",
            )
            .expect("write later.rb");
        },
    );
    assert_eq!(
        out,
        format!(
            ":late\nString\ntrue\nfalse\n\"short\"\n{}",
            "\"abstract\"\n".repeat(4)
        )
    );
}

/// The build is OUT OF TREE. A gem store is shared and often read only, so a
/// build that wrote into it would leave one project's artifacts where
/// another project reads them -- and would dirty this fixture in the repo.
#[test]
fn building_an_extension_leaves_the_gem_store_untouched() {
    if std::process::Command::new("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let store = crate::support::gem_store("ffi");
    let ext = store.join("gems/nativelib-1.0.0/ext/nativelib");
    let before: Vec<String> = listing(&ext);
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        ..Default::default()
    };
    zeo::check_program_with("require \"nativelib\"\n", &opts).expect("the extension builds");
    assert_eq!(
        listing(&ext),
        before,
        "the build wrote into the gem store; it must stage into the cache"
    );
}

fn listing(dir: &std::path::Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The lockfile picks the version, not the store.
///
/// The fixture store holds purelib 1.0.0 AND 2.0.0 while the lockfile pins
/// 1.0.0, so a resolver that took the newest -- which is what `require` does
/// in a plain RubyGems process -- would answer 2.0.0. This compiles and RUNS
/// the program, because reaching codegen only proves a version resolved, not
/// which one ended up in the binary.
#[test]
fn the_lockfile_selects_the_version_when_the_store_holds_several() {
    let store = crate::support::gem_store("ffi");
    let opts = zeo::CompileOptions {
        gem_paths: vec![store.clone()],
        lockfile: Some(store.join("Gemfile.lock")),
        ..Default::default()
    };
    let out = crate::support::compile_link_run(
        "require \"purelib\"\nputs Purelib::VERSION\n",
        &opts,
        &[],
        &[],
    );

    assert_eq!(
        out.stdout, "1.0.0\n",
        "the store also holds purelib 2.0.0; the lockfile pins 1.0.0"
    );
}

// -- The fiber-backed Enumerator (per CRuby's enumerator.c).
// Every positive expectation below is oracle-verified against ruby 4.0.6.

// --- A runtime-installed singleton method threads its call-site block
// through ProcData, so `yield`/`block_given?`/`&blk` work inside a
// per-object singleton (`def obj.m`, `class << obj`) and a `def` in a
// Class.new block.

// A variadic `attach_function [.., :varargs]` builds its call interface at
// runtime through libffi: `snprintf` formats mixed int/string/double varargs
// into a buffer (and a call with no varargs at all still works). Oracle-pinned
// against ruby 4.0.6 + the real `ffi` gem.

// A `callback` type + a Ruby Proc passed for that argument becomes a libffi
// closure the C side calls back into: `qsort` and `bsearch` are driven by Ruby
// comparators, ascending and descending.

// An exception raised inside a callback cannot unwind through the C frames, so
// it is stashed and re-raised once the C function returns.

/// What stringio asks of the C API, in one small class. The expected text is
/// ruby 4.0.6's own output for the same extension and program.
///
/// - `rb_io_puts` and its family write through the receiver's `write`, so a
///   class may register them as its own `puts`;
/// - a C method has a frame, which `backtrace`, `rb_notimplement` and
///   `RETURN_ENUMERATOR` all read;
/// - the `FL_USER` bits C sets on an object outlive the call;
/// - `rb_io_extract_modeenc` reads a mode and its keywords;
/// - `rb_stdout` follows `$stdout`.
#[test]
fn a_c_class_that_writes_like_an_io_matches_ruby() {
    if !crate::support::have("cc") {
        eprintln!("skipping: this machine has no C compiler");
        return;
    }
    let out = run_with_native_c(
        r##"#include <ruby.h>
#include <ruby/io.h>
#include <ruby/encoding.h>
#define OPEN FL_USER4
static const rb_data_type_t sink_type = { "sink", { 0, 0, 0 }, 0, 0, 0 };
static VALUE sink_alloc(VALUE k) { return TypedData_Wrap_Struct(k, &sink_type, 0); }
static VALUE sink_open(VALUE self) { RBASIC(self)->flags |= OPEN; return self; }
static VALUE sink_open_p(VALUE self) { return RBASIC(self)->flags & OPEN ? Qtrue : Qfalse; }
static VALUE sink_copy(VALUE self, VALUE o) { return rb_convert_type(o, T_DATA, "Sink", "to_sink"); }
static VALUE sink_int(VALUE self, VALUE o) { return rb_convert_type(o, T_FIXNUM, "Integer", "to_int"); }
static VALUE sink_none(VALUE self) { rb_notimplement(); return Qnil; }
static VALUE sink_fail(VALUE self) { rb_raise(rb_eIOError, "closed"); return Qnil; }
static VALUE sink_size(VALUE self, VALUE args, VALUE e) { return LONG2FIX(RARRAY_LEN(args)); }
static VALUE sink_items(int argc, VALUE *argv, VALUE self) {
    RETURN_SIZED_ENUMERATOR(self, argc, argv, sink_size);
    rb_yield(rb_keyword_given_p() ? ID2SYM(rb_intern("keywords")) : Qnil);
    return self;
}
static VALUE sink_mode(int argc, VALUE *argv, VALUE self) {
    VALUE mode, opt, perm = Qnil;
    int oflags;
    enum rb_io_mode fmode;
    struct rb_io_encoding c;
    rb_scan_args(argc, argv, "01:", &mode, &opt);
    rb_io_extract_modeenc(&mode, &perm, opt, &oflags, &fmode, &c);
    return rb_ary_new_from_args(5, mode, INT2FIX(fmode),
        c.enc ? rb_enc_from_encoding(c.enc) : Qnil,
        c.enc2 ? rb_enc_from_encoding(c.enc2) : Qnil, c.ecopts);
}
static VALUE sink_vars(VALUE self) {
    return rb_ary_new_from_args(5, rb_stdout == rb_gv_get("$stdout") ? Qtrue : Qfalse,
        rb_rs, rb_default_rs, rb_output_fs, rb_output_rs);
}
void Init_nativelib(void) {
    VALUE sink = rb_define_class("Sink", rb_cObject);
    rb_define_alloc_func(sink, sink_alloc);
    rb_define_method(sink, "open", sink_open, 0);
    rb_define_method(sink, "open?", sink_open_p, 0);
    rb_define_method(sink, "copy", sink_copy, 1);
    rb_define_method(sink, "int", sink_int, 1);
    rb_define_method(sink, "none", sink_none, 0);
    rb_define_method(sink, "fail", sink_fail, 0);
    rb_define_method(sink, "items", sink_items, -1);
    rb_define_method(sink, "puts", rb_io_puts, -1);
    rb_define_method(sink, "print", rb_io_print, -1);
    rb_define_method(sink, "printf", rb_io_printf, -1);
    rb_define_method(sink, "<<", rb_io_addstr, 1);
    rb_define_singleton_method(sink, "mode", sink_mode, -1);
    rb_define_singleton_method(sink, "vars", sink_vars, 0);
}
"##,
        r##"require "nativelib"
class Log < Sink
  def write(*parts) = (@parts ||= []).concat(parts)
  attr_reader :parts
end
def attempt
  yield
rescue Exception => e
  [e.class, e.message, e.backtrace.first[/in .*/], e.cause.class]
end
log = Log.new
log.puts "a", ["b\n", [nil]]
log.puts
log.print 1, "c"
log.printf "%03d", 7
p (log << :d).equal?(log), log.parts

sink = Sink.new.open
p sink.open?, Sink.new.open?, sink.copy(sink).equal?(sink)
p attempt { sink.copy(1) }, attempt { sink.int(nil) }, attempt { sink.int("x") }
p attempt { sink.none }
p attempt { begin; raise "first"; rescue; sink.fail; end }
p attempt { sink.open 1 }
p attempt { Sink.mode("r", mode: "w") }

items = sink.items(1, 2)
p items.size, items.to_a, sink.items(3, k: 1).to_a, items.inspect[/:items.*/]

p Sink.mode, Sink.mode("w+"), Sink.mode("rb"), Sink.mode("r:utf-16le:utf-8")
p Sink.mode("r:bom|utf-8"), Sink.mode("rt"), Sink.mode(File::RDWR)
p Sink.mode(mode: "a", encoding: "ascii"), Sink.mode("r", internal_encoding: "-")
p Sink.mode("w", crlf_newline: true, replace: "?"), Sink.mode("r", binmode: true)
p attempt { Sink.mode("rq") }, attempt { Sink.mode("r:utf-16le") }
p attempt { Sink.mode("r:utf-8", encoding: "ascii") }, attempt { Sink.mode("rb", textmode: true) }

p Sink.vars
real, $stdout = $stdout, log
vars = Sink.vars
$stdout = real
p vars.first, Sink.vars.first
"##,
        |_| {},
    );
    assert_eq!(
        out,
        r##"true
["a", "\n", "b\n", "\n", "\n", 1, "c", "007", :d]
true
false
true
[TypeError, "can't convert Integer into Sink", "in 'Sink#copy'", NilClass]
[TypeError, "no implicit conversion of nil into Integer", "in 'Sink#int'", NilClass]
[TypeError, "no implicit conversion of String into Integer", "in 'Sink#int'", NilClass]
[NotImplementedError, "none() function is unimplemented on this machine", "in 'Sink#none'", NilClass]
[IOError, "closed", "in 'Sink#fail'", RuntimeError]
[ArgumentError, "wrong number of arguments (given 1, expected 0)", "in 'Sink#open'", NilClass]
[ArgumentError, "mode specified twice", "in 'Sink.mode'", NilClass]
2
[nil]
[:keywords]
":items(1, 2)>"
[nil, 1, nil, nil, nil]
["w+", 2179, nil, nil, nil]
["rb", 5, #<Encoding:BINARY (ASCII-8BIT)>, nil, nil]
["r:utf-16le:utf-8", 1, #<Encoding:UTF-8>, #<Encoding:UTF-16LE>, nil]
["r:bom|utf-8", 1048577, #<Encoding:UTF-8>, nil, nil]
["rt", 4097, nil, nil, nil]
[2, 3, nil, nil, nil]
["a", 194, #<Encoding:US-ASCII>, nil, nil]
["r", 1, nil, nil, nil]
["w", 6274, nil, nil, {replace: "?"}]
["r", 5, #<Encoding:BINARY (ASCII-8BIT)>, nil, nil]
[ArgumentError, "invalid access mode rq", "in 'Sink.mode'", NilClass]
[ArgumentError, "ASCII incompatible encoding needs binmode", "in 'Sink.mode'", NilClass]
[ArgumentError, "encoding specified twice", "in 'Sink.mode'", NilClass]
[ArgumentError, "both textmode and binmode specified", "in 'Sink.mode'", NilClass]
[true, "\n", "\n", nil, nil]
true
true
"##
    );
}
