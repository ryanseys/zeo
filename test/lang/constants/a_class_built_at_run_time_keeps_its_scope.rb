# A class whose superclass only the run time knows has the scope any class has.
module Outer
  X = :outer
  class Dyn < Struct.new(:a, :b)
    X = :dyn
    ERR = Class.new(StandardError)
    def self.make(*) = new(1, X)
    def x = X
    def nest = Module.nesting
    def each_x = [1, 2].map { |i| [i, X, Inner::DEEP] }
    def r
      raise ERR, "no"
    rescue ERR => e
      [e.class, e.message]
    end
    module Inner
      DEEP = X
      def self.go = [X, DEEP, Module.nesting]
      class << self
        def sc = [X, DEEP, Module.nesting.size]
      end
    end
    p local_variables, binding.local_variables
    l = 5
    p local_variables
    define_method(:dm) { [X, l, Inner.go] }
    if true
      def cond = X
    end
    [1].each { |q| p [q, X, Module.nesting] }
    begin
      Nope
    rescue NameError => e
      puts e.message
    end
    def miss = Nope2
    p defined?(X), defined?(Zed), defined?(Inner::DEEP)
  end
end
d = Outer::Dyn.make
p d.x, d.nest, d.each_x, d.r, d.dm, d.cond, Outer::Dyn::Inner.sc
begin; d.miss; rescue NameError => e; puts e.message; p e.backtrace_locations&.first&.label; end
2.times do |i|
  k = Class.new
  Object.const_set("K#{i}", k)
  class << k
    V = [name]
    def v = V
  end
end
p K0.v, K1.v
class Outer::Dyn
  X2 = X
  def x2 = [X2, Inner::DEEP, Module.nesting]
  class Inner2 < Struct.new(:z); def g = [X, X2]; end
  module Inner; NEW = DEEP; end
end
p d.x2, Outer::Dyn::Inner2.new.g, Outer::Dyn::Inner::NEW
def mk(b)
  b.class_eval do
    class << self
      W = 1
      def w = W
      @iv = self
      p @iv
    end
  end
end
mk(Outer); p Outer.w
class Outer::Dyn < Struct; end rescue p $!
class P < Struct.new(:a)
  K = 1
  class In
    p K
    J = 2
    class In2
      p K, J, Module.nesting
      def k = [K, J]
    end
    def k = [K, J]
  end
  p In.new.k, In::In2.new.k
end
o = Object.new
class << o
  K = 1
  class In
    p K
    J = 2
    def k = [K, J]
  end
  p In.new.k
end
module A
  class M; def hi = :m; end
  I = case when RUBY_ENGINE == "ruby" then M else Object end
  private_constant :I
  class L < I; end
  class C < L; end
  class L < I
    def n = C
  end
end
p A::L.new.n, A::L.new.hi, A::C.superclass.equal?(A::L)
__END__
[:l, :e]
[:l, :e]
[:l, :e]
[1, :dyn, [Outer::Dyn, Outer]]
uninitialized constant Outer::Dyn::Nope
"constant"
nil
"constant"
:dyn
[Outer::Dyn, Outer]
[[1, :dyn, :dyn], [2, :dyn, :dyn]]
[Outer::Dyn::ERR, "no"]
[:dyn, 5, [:dyn, :dyn, [Outer::Dyn::Inner, Outer::Dyn, Outer]]]
:dyn
[:dyn, :dyn, 4]
uninitialized constant Outer::Dyn::Nope2
"Outer::Dyn#miss"
[nil]
[nil]
[:dyn, :dyn, [Outer::Dyn]]
[:dyn, :dyn]
:dyn
#<Class:Outer>
1
#<TypeError: superclass mismatch for class Dyn>
1
1
2
[P::In::In2, P::In, P]
[1, 2]
[1, 2]
1
[1, 2]
A::C
:m
true
