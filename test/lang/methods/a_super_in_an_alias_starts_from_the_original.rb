# An alias keeps the class its body was written in and the name it was defined
# under: `super`, constants and `@@x` in it go from there.
class A1; K = :a1; def initialize = @v = 1; def n(x = 0) = [:A1n, x]; def k = K; end
class A2 < A1; K = :a2; @@c = 5; def n(x = 1) = [:A2n, K, @@c, __method__, super]; def bt = raise("x"); end
class A3 < A2; K = :a3
  alias_method :n3, :n; alias n4 n3; alias bt3 bt; alias k3 k
  def n(x = 3) = [:A3n, super]
end
a = A3.new
p a.n3, a.n4(7), a.n, a.k3
p A3.instance_method(:n3).owner, A3.instance_method(:n4).original_name
p A3.instance_method(:n4).inspect[/\S+\(x/], a.method(:n4).inspect[/\S+\(x/]
begin; a.bt3; rescue => e; puts e.backtrace_locations.map(&:label); end
class A4 < A3; def n3(*) = [:A4, super]; end
p A4.new.n3
class A2; def n(x = 9) = [:re, super]; end
p a.n3, a.n
module Mo; def g = [:Mo, super]; end
class G1; def g = :G1; end
class G2 < G1; include Mo; alias g2 g; def g = :G2; end
p G2.new.g2
module Cm; def cg = [:Cm, (super rescue :none)]; end
class G3; def self.cg = :G3; end
class G4 < G3; extend Cm; class << self; alias cg2 cg; def cg = :G4; alias cg3 cg; end; end
p G4.cg2, G4.cg3
class G5 < G4; class << self; alias_method :cg5, :cg2; end; def self.cg2 = [:G5, super]; end
p G5.cg5, G5.cg2
p G4.method(:cg2).inspect[/\S+\(\)/]
class Z1; def name = [:z1]; end
class Z2 < Z1; def initialize; @f = false; end; def name; return [:rec] if @f; @f = true; [:z2, *super]; end; end
class Z3 < Z2; alias_method :name3, :name; end
p Z3.new.name3
class Z4 < Z2; alias_method :name3, :name; def name = :over; end
p Z4.new.name3
module AS1; def foo = :a; end
module BS1; def foo = [:b, super]; end
class Base; extend AS1; extend BS1; end
class Tr < Base; class << self; def foo_quux = foo_baz; alias_method :foo_baz, :foo; alias_method :foo, :foo_quux; end; end
p Tr.foo
c = Class.new { def bar = "bar" }.new
c.define_singleton_method(:bar) { "super_" + super() }
p c.bar
s = Class.new { def bar = "bar" }.new
s.singleton_class.define_method(:bar) { "super_" + super() }
p s.bar
__END__
[:A2n, :a2, 5, :n, [:A1n, 1]]
[:A2n, :a2, 5, :n, [:A1n, 7]]
[:A3n, [:A2n, :a2, 5, :n, [:A1n, 3]]]
:a1
A3
:n
"A3(A2)#n4(n)(x"
"A3(A2)#n4(n)(x"
A2#bt
<main>
[:A4, [:A2n, :a2, 5, :n, [:A1n, 1]]]
[:A2n, :a2, 5, :n, [:A1n, 1]]
[:A3n, [:re, [:A1n, 3]]]
[:Mo, :G1]
[:Cm, :G3]
:G4
[:Cm, :G3]
[:G5, [:Cm, :G3]]
"G4.cg2(cg)()"
[:z2, :z1]
[:z2, :z1]
[:b, :a]
"super_bar"
"super_bar"
