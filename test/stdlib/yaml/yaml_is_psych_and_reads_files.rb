# psych's tree builder and visitors point at each other, one set per dump:
#@ gccheck: cycle leak: 162 objects (Array x59, Hash x42, Psych::Nodes::Scalar x13, Psych::Nodes::Document x7, Proc x5, Psych::ClassLoader x5, Psych::Nodes::Stream x5, Psych::ScalarScanner x5, Psych::TreeBuilder x5, Psych::Visitors::YAMLTree::Registrar x5, Psych::Nodes::Mapping x4, Psych::Visitors::RestrictedYAMLTree x4, Psych::Nodes::Sequence x2, Psych::Visitors::YAMLTree x1)
# `YAML` is Psych itself, under a second name that only `require "yaml"` makes.
require "tmpdir"
require "stringio"
require "psych"
p defined?(YAML)
require "yaml"
p YAML.equal?(Psych), YAML.name, YAML::LOADER_VERSION

module YAML
  def self.twice(text) = load(text) * 2
end
p Psych.twice("21")

def refusal
  yield
rescue Psych::Exception, SystemCallError => e
  puts "#{e.class}: #{e.message}"
end

# Every loader reads a file too, and an IO as well as a String.
Dir.mktmpdir do |dir|
  Dir.chdir(dir) do
    File.write("alias.yml", "base: &b\n  x: 1\ncopy: *b\n")
    File.write("symbol.yml", "\u{FEFF}name: :sym\n")
    File.write("empty.yml", "")

    p YAML.unsafe_load_file("alias.yml", symbolize_names: true)
    p YAML.unsafe_load_file("alias.yml", freeze: true).frozen?
    p YAML.safe_load_file("alias.yml", aliases: true)
    refusal { YAML.load_file("alias.yml") }
    p YAML.load_file("symbol.yml")
    refusal { YAML.safe_load_file("symbol.yml") }
    p YAML.safe_load_file("symbol.yml", permitted_classes: [Symbol])
    p YAML.load_file("empty.yml", fallback: 1), YAML.unsafe_load_file("empty.yml")
    p YAML.parse_file("alias.yml").to_ruby, YAML.parse_file("empty.yml")
    refusal { YAML.load_file("missing.yml") }
    p File.open("alias.yml") { |f| YAML.unsafe_load(f) }
  end
end
p YAML.load(StringIO.new("- 1\n- two\n"))
p YAML.load_stream(StringIO.new("--- 1\n--- 2\n"))

# The restricted halves of `load_stream` and `dump`.
p YAML.safe_load_stream("--- 1\n--- [a, b]\n")
refusal { YAML.safe_load_stream("--- :a\n") }
puts YAML.safe_dump({ "a" => [1, 2.5, nil, true, "s"] })
puts YAML.safe_dump({ "a" => :b }, permitted_symbols: [:b], permitted_classes: [Symbol])
refusal { YAML.safe_dump({ "a" => :b }) }
refusal { YAML.safe_dump(Object.new) }
puts YAML.dump_stream(1, ["a"], { "k" => 2 })
__END__
nil
true
"Psych"
"0.4.0"
42
{base: {x: 1}, copy: {x: 1}}
true
{"base" => {"x" => 1}, "copy" => {"x" => 1}}
Psych::AliasesNotEnabled: Alias parsing was not enabled. To enable it, pass `aliases: true` to `Psych::load` or `Psych::safe_load`.
{"name" => :sym}
Psych::DisallowedClass: Tried to load unspecified class: Symbol
{"name" => :sym}
1
false
{"base" => {"x" => 1}, "copy" => {"x" => 1}}
false
Errno::ENOENT: No such file or directory @ rb_sysopen - missing.yml
{"base" => {"x" => 1}, "copy" => {"x" => 1}}
[1, "two"]
[1, 2]
[1, ["a", "b"]]
Psych::DisallowedClass: Tried to load unspecified class: Symbol
---
a:
- 1
- 2.5
-
- true
- s
---
a: :b
Psych::DisallowedClass: Tried to dump unspecified class: Symbol(:b)
Psych::DisallowedClass: Tried to dump unspecified class: Object
--- 1
---
- a
---
k: 2
