# `eval` source is compiled on its own, and what it asks about was defined by
# the program around it. zeo answered from the source alone, so a constant or a
# method the program had added was missing: `eval "defined?(Mine)"` was nil, and
# an `if` guarded by it took the wrong branch.

class Mine
  def added = 1
end
class Array
  def added = 1
  def self.added = 1
end
class String
  ADDED = 1
end

eval "p defined?(Mine), defined?(NotHere), defined?(String)"
eval "p(defined?(Mine) ? :yes : :no)"
eval "p :if if defined?(Mine); p :unless unless defined?(Mine)"
eval <<~RUBY
  p((if [].respond_to?(:added) then :yes else :no end))
  p((if Array.respond_to?(:added) then :yes else :no end))
  p((if Array.method_defined?(:added) then :yes else :no end))
  p((if Array.instance_methods.include?(:added) then :yes else :no end))
  p((if String.const_defined?(:ADDED) then :yes else :no end))
  p((if [].respond_to?(:map) then :yes else :no end))
RUBY

# A snippet searches every class written around the `eval`, innermost first.
module Outer
  LIMIT = 1

  class Inner
    def self.read = eval("LIMIT")
    def in_a_block = [1].map { |x| eval("LIMIT + x") }
    def through_a_binding = eval("LIMIT", binding)

    def ask
      eval("[defined?(LIMIT), defined?(Outer::LIMIT), defined?(::LIMIT), defined?(Inner), defined?(Nope::LIMIT)]")
    end
  end
end
p Outer::Inner.read, Outer::Inner.new.in_a_block, Outer::Inner.new.through_a_binding
p Outer::Inner.new.ask
p Outer.module_eval("defined?(LIMIT)")

eval <<~RUBY
  module Outer
    p defined?(LATER)
    LATER = 1
    p defined?(LATER)
    class Deeper
      p defined?(LATER)
    end
  end
RUBY

# A leading `::` names the top level from inside a class as well.
eval <<~RUBY
  class Mine
    module ::Process; end
    def status = Process::Status
  end
RUBY
p Mine.new.status, Mine.constants
__END__
"constant"
nil
"constant"
:yes
:if
:yes
:yes
:yes
:yes
:yes
:yes
1
[2]
1
["constant", "constant", nil, "constant", nil]
"constant"
nil
"constant"
"constant"
Process::Status
[]
