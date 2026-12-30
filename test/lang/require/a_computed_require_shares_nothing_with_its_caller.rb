# A file that only a computed path names is compiled when it is required. It
# has to run as it would from a literal path: at the top level, whatever method
# or class required it, with a `return` that ends the file and not the program.
#
# zeo ran such a file as an `eval` in the requiring scope, and refused valid
# ones: a `yield` in `def obj.each` was "Invalid yield", and a class or module
# whose body assigned a `Struct.new` was a syntax error.

DIR = File.join(__dir__, "a_computed_require_shares_nothing_with_its_caller")

module Outer
  class Loader
    LIMIT = 99

    def load_it(name)
      outer_local = 1
      require File.join(DIR, name)
    end
  end
end

def loader = Outer::Loader.new
p loader.load_it("definitions") { :block }
p top_level_method, Object.private_method_defined?(:top_level_method)
p Outer::Loader.const_defined?(:Pair, false)

p loader.load_it("returns_early"), loader.load_it("returns_early")
p load(File.join(DIR, "returns_early.rb"))

begin
  loader.load_it("raises")
rescue => e
  puts e.backtrace.first.sub(DIR, "DIR")
end
__END__
main
[]
false
"Limits"
5
1
2
3
"Pair"
8
Nested::Point
Nested::Helpers
3
Child::Line
Parent::Line
1
true
:top
true
false
before
1
true
false
before
1
true
DIR/raises.rb:2:in '<top (required)>'
