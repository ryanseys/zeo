# `when SomeClass` asks `SomeClass === x`. While nothing has given a class its
# own `===` that is a question about ancestors, and is answered as one. A
# class, its singleton, a mix-in or `Module` itself can take it over later.

class Shape; end
class Circle < Shape; end
module Tagged; end
class Square < Shape
  include Tagged
end

def kind(x)
  case x
  when Circle then :circle
  when Tagged then :tagged
  when Shape then :shape
  when Integer, Float then :number
  when Class then :class
  when nil then :nil
  else :other
  end
end

things = [Circle.new, Square.new, Shape.new, 1, 2.5, 2**70, Shape, nil, "s", BasicObject.new]
2.times { p things.map { |t| kind(t) } }

# One object joins a module.
o = Shape.new
p kind(o)
o.extend(Tagged)
p kind(o), kind(Shape.new)

# A class joins one while the program runs.
Shape.send(:include, Tagged)
p kind(Shape.new)
String.include(Tagged)
p kind("s")

# A class with its own `===`, given to it late.
def Circle.===(x) = x == 7 || super
p kind(7), kind(Circle.new), kind(8)

# From a module it extends.
module Picky
  def ===(x) = x.equal?(:pick)
end
Shape.extend(Picky)
p kind(:pick), Shape === Shape.new

# One that raises.
def Tagged.===(_) = raise("no")
2.times do
  kind(Shape.new)
rescue => e
  puts e.message, e.backtrace_locations.first.lineno
end
class << Tagged
  remove_method :===
end
p kind(Square.new)

# And `Module` itself.
class Module
  alias_method :old_case_eq, :===
  def ===(x) = x == :all || old_case_eq(x)
end
p kind(:all), kind(1), kind(nil)
__END__
[:circle, :tagged, :shape, :number, :number, :number, :class, :nil, :other, :other]
[:circle, :tagged, :shape, :number, :number, :number, :class, :nil, :other, :other]
:shape
:tagged
:shape
:tagged
:tagged
:circle
:circle
:number
:circle
false
no
51
no
51
:tagged
:tagged
:number
:nil
