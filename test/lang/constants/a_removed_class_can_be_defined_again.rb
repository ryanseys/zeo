# After `remove_const`, a `class` of the same name is a new class. Objects of
# the old one, and classes below it, keep what they had.
class Foo; def a = 1; X = 1; end
f = Foo.new
Object.send(:remove_const, :Foo)
p defined?(Foo)
Foo = Class.new { def b = 2 }
p Foo.new.b, (Foo.new.a rescue :no), Foo.name, f.class, f.class == Foo, Foo.const_defined?(:X)
Object.send(:remove_const, :Foo)
class Foo; def c = 3; end
p Foo.new.c, (Foo.new.b rescue :no), (Foo.new.a rescue :no), Foo.instance_methods(false)
module Ns; class In; def w = 1; end; module Mo; K = 1; def self.k = K; end; def self.t = In.new; end
class SubIn < Ns::In; def s = 1; end
p Ns.t.w, Ns::Mo.k, SubIn.new.w, SubIn.superclass
Ns.send(:remove_const, :In)
begin; Ns::In; rescue NameError => e; p e.message; end
begin; Ns.t; rescue NameError => e; p e.message; end
p Ns.constants.sort, defined?(Ns::In)
module Ns; class In; def v = 2; end; end
p Ns.t.v, (Ns.t.w rescue :no), SubIn.new.w, SubIn.superclass == Ns::In, SubIn.superclass
Ns.module_eval { remove_const(:Mo) }
module Ns; module Mo; def self.k = 2; end; end
p Ns::Mo.k, Ns::Mo.const_defined?(:K, false)
class Err < StandardError; def initialize(m = "dflt") = super; end
begin; raise Err; rescue Err => e; p e.message; end
Object.send(:remove_const, "Err")
class Err < ArgumentError; attr_reader :z; def self.make = new("q").tap { _1.instance_variable_set(:@z, 1) }; end
begin; raise Err.make; rescue Err => e; p e.message, e.z, e.class, Err.superclass; end
class Keep
  LIMIT = 3
  class << self; def lim = LIMIT; private def sec = 1; end
  @@n = 0
  def inc = @@n += 1
  include Comparable
  def <=>(o) = 0
  protected def pr = 1
  private
  def hid = 2
end
p Keep.lim, Keep.new.inc, Keep.new.inc, Keep.new == Keep.new, (Keep.sec rescue 0), (Keep.new.hid rescue 0), (Keep.new.pr rescue 0)
class Keep; def more = LIMIT; end
p Keep.new.more, Keep.new.inc
old = Object.send(:remove_const, :Keep)
p old, old.name, old.new.inc
begin; Object.send(:remove_const, :Keep); rescue NameError => e; p e.message; end
__END__
nil
2
:no
"Foo"
Foo
false
false
3
:no
:no
[:c]
1
1
1
Ns::In
"uninitialized constant Ns::In"
"uninitialized constant Ns::In"
[:Mo]
nil
2
:no
1
false
Ns::In
2
false
"dflt"
"q"
1
Err
ArgumentError
3
1
2
true
0
0
0
3
3
Keep
"Keep"
4
"constant Object::Keep not defined"
