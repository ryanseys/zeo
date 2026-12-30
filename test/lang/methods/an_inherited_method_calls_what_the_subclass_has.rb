# A method written in a parent class and run on a subclass calls the method the
# subclass has: the parent's own body where nothing replaced it, and otherwise the
# override, however and whenever that came to be.
class Shape
  def initialize(n) = @n = n
  def total(k) = scaled(k) + area
  def scaled(k) = k < 1 ? 0 : 1 + scaled(k - 1)
  def area = @n * 2
  def label(x) = [tag(x), self.class.name]
  def tag(x) = "s#{x}#{@n}"
  def gone(x) = maybe(x)
  def maybe(x) = [:maybe, x]
end
class Sq < Shape
  def area = @n * @n
end
class Ci < Shape
  def initialize(n)
    super
    @extra = 1; @more = 2; @w = 3; @z = 4; @q = 5
  end
  def tag(x) = "c" + super
end
class Tri < Shape; end
class Hex < Tri; end
class Oct < Hex; end
class Un < Shape
  undef_method :maybe if ENV["PATH"]
end
all = [Shape, Sq, Ci, Tri, Hex, Oct, Un].map { |c| c.new(3) }
show = -> { p all.map { |s| [s.total(4), *s.label(1), (s.gone(2) rescue $!.message)] } }
show.()
sq = Sq.new(5)
p sq.scaled(3), sq.total(2)
t = Tri.new(2)
def t.scaled(k) = 100
p t.total(1), Tri.new(2).total(1), Shape.new(2).total(1)
one = Shape.new(1)
def one.area = 1000
p one.total(1), sq.total(2), Hex.new(1).total(1)
Tri.class_eval("def scaled(k) = -k")
show.()
Hex.define_method(:tag) { |x| [:hex, x] }
show.()
module Deco; def area = super + 0.5; end
Sq.include Deco
Oct.prepend Deco
show.()
class Shape
  def area = 7
end
show.()
class DynBase < Shape; end
D = Class.new(DynBase) { def tag(x) = :dyn }
p D.new(1).label(2), D.new(1).total(2)
__END__
[[10, "s13", "Shape", [:maybe, 2]], [13, "s13", "Sq", [:maybe, 2]], [10, "cs13", "Ci", [:maybe, 2]], [10, "s13", "Tri", [:maybe, 2]], [10, "s13", "Hex", [:maybe, 2]], [10, "s13", "Oct", [:maybe, 2]], [10, "s13", "Un", "undefined method 'maybe' for an instance of Un"]]
3
27
104
5
5
1001
27
3
[[10, "s13", "Shape", [:maybe, 2]], [13, "s13", "Sq", [:maybe, 2]], [10, "cs13", "Ci", [:maybe, 2]], [2, "s13", "Tri", [:maybe, 2]], [2, "s13", "Hex", [:maybe, 2]], [2, "s13", "Oct", [:maybe, 2]], [10, "s13", "Un", "undefined method 'maybe' for an instance of Un"]]
[[10, "s13", "Shape", [:maybe, 2]], [13, "s13", "Sq", [:maybe, 2]], [10, "cs13", "Ci", [:maybe, 2]], [2, "s13", "Tri", [:maybe, 2]], [2, [:hex, 1], "Hex", [:maybe, 2]], [2, [:hex, 1], "Oct", [:maybe, 2]], [10, "s13", "Un", "undefined method 'maybe' for an instance of Un"]]
[[10, "s13", "Shape", [:maybe, 2]], [13, "s13", "Sq", [:maybe, 2]], [10, "cs13", "Ci", [:maybe, 2]], [2, "s13", "Tri", [:maybe, 2]], [2, [:hex, 1], "Hex", [:maybe, 2]], [2.5, [:hex, 1], "Oct", [:maybe, 2]], [10, "s13", "Un", "undefined method 'maybe' for an instance of Un"]]
[[11, "s13", "Shape", [:maybe, 2]], [13, "s13", "Sq", [:maybe, 2]], [11, "cs13", "Ci", [:maybe, 2]], [3, "s13", "Tri", [:maybe, 2]], [3, [:hex, 1], "Hex", [:maybe, 2]], [3.5, [:hex, 1], "Oct", [:maybe, 2]], [11, "s13", "Un", "undefined method 'maybe' for an instance of Un"]]
[:dyn, "D"]
9
