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
