# File takes anything that answers to_path. A singleton, a private method and
# method_missing all count, and what to_path gives may itself need to_str.
require "tmpdir"

Dir.mktmpdir do |dir|
  file = File.join(dir, "a.txt")
  File.write(file, "hello")

  single = Object.new
  single.define_singleton_method(:to_path) { file }
  p File.read(single)

  hidden = Class.new { define_method(:to_path) { file }; private :to_path }.new
  p File.size(hidden)

  ghost = Class.new do
    define_method(:method_missing) { |name, *| name == :to_path ? file : super(name) }
    def respond_to_missing?(name, _all) = name == :to_path
  end.new
  p File.exist?(ghost)

  inner = Object.new
  inner.define_singleton_method(:to_str) { file }
  outer = Object.new
  outer.define_singleton_method(:to_path) { inner }
  p File.basename(outer)

  begin
    File.exist?(Object.new)
  rescue TypeError => e
    puts e.message
  end
end
__END__
"hello"
5
true
"a.txt"
no implicit conversion of Object into String
