# One call site, many receiver classes. What each class answers is remembered,
# and every later change to one of them has to show at the same site.
class Leaf; def size = 1; end
class Pair; def size = 2; end
class Trio < Pair; end
class Quad < Pair; def size = 4; end
module Tall; def size = super * 10; end

def sizes(all) = all.map { |x| x.size }
def kinds(all)
  all.map do |x|
    case x
    when Leaf then :leaf
    when Quad then :quad
    when Pair then :pair
    when Integer then :int
    else :other
    end
  end
end

ALL = [Leaf.new, Pair.new, Trio.new, Quad.new, "four", [0] * 5]
2.times { p sizes(ALL) }
2.times { p kinds(ALL + [7]) }

class Pair; def size = 20; end
p sizes(ALL)
Leaf.include(Tall)
p sizes(ALL)
Quad.prepend(Tall)
p sizes(ALL)
Trio.define_method(:size) { 3 }
p sizes(ALL)
def (ALL[0]).size = 99
p sizes(ALL)

def Leaf.===(other) = other == 7
p kinds(ALL + [7])
class Module; alias_method :plain_eqq, :===; end
def Pair.===(other) = false
p kinds(ALL + [7])

class Quad; private :size; end
begin
  sizes(ALL)
rescue NoMethodError => e
  puts e.message
end

# An instance variable of a class belongs to that class alone.
class Counter
  class << self
    attr_reader :n
    def bump = @n = (@n || 0) + 1
  end
end
class Other < Counter; end
3.times { Counter.bump }
Other.bump
p Counter.n, Other.n
p Counter.remove_instance_variable(:@n), Counter.n, Other.n
Counter.bump
p Counter.n, Counter.instance_variables
__END__
[1, 2, 2, 4, 4, 5]
[1, 2, 2, 4, 4, 5]
[:leaf, :pair, :pair, :quad, :other, :other, :int]
[:leaf, :pair, :pair, :quad, :other, :other, :int]
[1, 20, 20, 4, 4, 5]
[1, 20, 20, 4, 4, 5]
[1, 20, 20, 40, 4, 5]
[1, 20, 3, 40, 4, 5]
[99, 20, 3, 40, 4, 5]
[:other, :pair, :pair, :quad, :other, :other, :leaf]
[:other, :other, :other, :other, :other, :other, :leaf]
3
1
3
nil
1
1
[:@n]
