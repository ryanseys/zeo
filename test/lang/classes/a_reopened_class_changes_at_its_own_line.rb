# A class reopened later: what the second body defines, undefines or makes
# private is not there above it, and the inherited method answers until then.
module Mx; def hi = "mx"; end
class Q1; include Mx; def self.make = :base; end
class Q2 < Q1; end
def go(o) = o.hi
p go(Q2.new), Q2.make, Q2.instance_methods(false), Q2.method_defined?(:hi, false), Q2.instance_method(:hi).owner
class Q2; def hi = "q2>" + super; def self.make = [super]; end
p go(Q2.new), Q2.make, Q2.instance_methods(false)
class Q3 < Q1; def other = hi; end
p Q3.new.other
class Q3; def hi = "q3"; end
p Q3.new.other
class Pair; def size = 2; end
class Trio < Pair; end
p Trio.new.size
class Trio; undef size; end
begin; Trio.new.size; rescue NoMethodError => e; puts e.message; end
class Trio; def size = 9; end
p Trio.new.size
class P1; def initialize(a = 1) = @a = a; attr_reader :a; end
class C1 < P1; end
def mk = C1.new
2.times { p mk.a }
class C1; def initialize(b = 5) = super(b * 2); end
2.times { p mk.a }
class L1; end
def split(v) = [v].each { |a, b| p [a.class, b] }
split(L1.new)
class L1; def to_ary = [1, 2]; end
split(L1.new)
class PP1; def go = 1; private def sec = 2; end
class CC1 < PP1; end
begin; p CC1.new.sec; rescue NoMethodError => e; puts e.message; end
class CC1; public :sec; def go = 7; end
p CC1.new.sec, CC1.new.go, CC1.instance_method(:go).owner
class PC; def self.k = 1; end
class CC < PC; end
p CC.k
class CC; private_class_method :k; end
begin; CC.k; rescue NoMethodError => e; puts e.message; end
p PC.k
__END__
"mx"
:base
[]
false
Mx
"q2>mx"
[:base]
[:hi]
"mx"
"q3"
2
undefined method 'size' for an instance of Trio
9
1
1
10
10
[L1, nil]
[Integer, 2]
private method 'sec' called for an instance of CC1
2
7
CC1
1
private method 'k' called for class CC
1
