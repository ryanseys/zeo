# A computed path names a file no compile sees, so the compiler does not know
# the classes in it. The program after the `require` still builds on them. zeo
# took an unknown name for a missing one: it dropped the class whose superclass
# it did not know, and dropped the `include` and kept the class.

library = "library"
require File.join(__dir__, "a_class_can_build_on_a_file_loaded_at_run_time", library)

class Including
  include Library::Mixed
  p ancestors.first(2)
end
p Including.new.mixed

class Extended
  extend Library::Extending
  p extending
end

class Prepending
  prepend Library::Mixed
  p ancestors.first(2)
end

class Derived < Library::Base
  def twice = [base, base]
  p superclass
end
p Derived.new.twice

class Derived
  def again = twice.size
end
p Derived.new.again

class Further < Derived
  def third = again + 1
end
p Further.new.third, Further.ancestors.first(3)

class Library::Added
  def added = true
end
p Library::Added.new.added

module Wrapper
  SIZE = 7
  class Inner < Library::Base
    def size = SIZE
    def self.make = new
  end
  p Inner.make.size
end
p Wrapper::Inner.new.base

begin
  class NeverMade < Library::Missing
  end
rescue NameError => e
  p e.message, defined?(NeverMade)
end

class Broken
  include Library::Missing
rescue NameError => e
  p e.message, self
end
__END__
[:included, Including]
[Including, Library::Mixed]
:mixed
[:extended, Extended]
:extending
[Library::Mixed, Prepending]
[:inherited, Derived]
Library::Base
[:base, :base]
2
[:inherited, Further]
3
[Further, Derived, Library::Base]
true
[:inherited, Wrapper::Inner]
7
:base
"uninitialized constant Library::Missing"
nil
"uninitialized constant Library::Missing"
Broken
