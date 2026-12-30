# `module X` where X holds a class the run time made is refused, and one over
# what `Module.new` answered reopens it.
X = Class.new
Y = Module.new
module Y
  Z = 1
  def self.y = Z
  def hi = :hi
end
p Y.y, Y::Z, Class.new { include Y }.new.hi

begin
  module X
    def x = 1
  end
rescue TypeError => e
  puts e.message.lines.first
end
p X.method_defined?(:x)

begin
  class Y
  end
rescue TypeError => e
  puts e.message.lines.first
end
__END__
1
1
:hi
X is not a module
false
Y is not a class
