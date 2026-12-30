# A constant that loads its file when it is named.
require "zeitwerk"
require "tmpdir"
Dir.mktmpdir do |dir|
  Dir.mkdir("#{dir}/foo")
  File.write("#{dir}/foo/bar.rb", "module Foo; class Bar; def x = 1; end; end")
  loader = Zeitwerk::Loader.new
  loader.push_dir(dir)
  loader.setup
  p Foo::Bar.new.x
end
__END__
1
