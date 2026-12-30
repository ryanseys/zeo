# A class exists once its file has run, and not before. zeo compiles the file
# in ahead of time, so the class is in its tables from the start, and each
# place that reads one has to notice that the file has not run yet.
#
# Pry and CodeRay load their plugins this way: a `const_missing` hook requires
# the file a constant names. The hook never fired when the constant was only
# the scope of another (`Encoders::Term::COLORS`), the receiver of `new`, a
# superclass or a mixed-in module, so each read a class with an empty body.

module PluginHost
  def const_missing(name)
    puts "missing #{name}"
    require File.join(__dir__, "a_class_does_not_exist_before_its_file_runs", "#{name.to_s.downcase}.rb")
    const_get(name)
  end
end

module Encoders
  extend PluginHost
end

p defined?(Encoders::Term), Encoders.const_defined?(:Term), Encoders.constants

class Highlighter
  def self.color = Encoders::Term::COLORS[:a]
end
p Highlighter.color
p Encoders.constants

p Encoders::Counter.new(3).value

class Page
  include Encoders::Tagged
  p tag
end
p Page.new.mixed_in

class Terminal < Encoders::Base
  p WIDTH
end
p Terminal.superclass
__END__
nil
false
[]
missing Term
term.rb
1
[:Term]
missing Counter
counter.rb
3
missing Tagged
tagged.rb
:tagged
true
missing Base
base.rb
80
Encoders::Base
