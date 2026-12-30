# `class << object` runs its body once, as a class body: its own `self`,
# locals, constants and nesting.
def h(s) = s.gsub(/0x\h+/, "0x")
x = +"test"
class << x
  puts h(self.inspect), h(Module.nesting.inspect), h([1].map { self }.inspect)
  def zork = 1
  p instance_methods(false)
end
class << x
  m = method :name
  p m.receiver == self
end
o = Object.new
class << o
  y = 5
  z = [1, 2].map { |i| i + y }
  p y, z
  attr_accessor :q
  define_method(:w) { y }
  K = 3
  def k = K
  private def pv = 1
  p((o rescue $!.class))
end
p o.w, o.k
p defined?(K)
p defined?(y)
begin; o.pv; rescue NoMethodError => e; puts h(e.message); end
a = Object.new
b = Object.new
[a, b].each_with_index do |t, i|
  class << t
    V = Object.new
    def v = V
  end
end
p a.v.equal?(b.v)
p a.singleton_class.const_get(:V).equal?(a.v)
p a.singleton_class.constants
o1 = Object.new; o2 = Object.new
class << o1
  KK = 1
  def k = KK
  class In; def hi = :hi1; end
  def i = In.new.hi
end
class << o2
  KK = 2
  def k = KK
end
p o1.k, o2.k, o1.singleton_class::KK, o2.singleton_class.const_get(:KK)
p o1.singleton_class.constants.sort, o1.i
p defined?(KK), Object.const_defined?(:KK)
class Made
  def self.mk(n)
    o = new
    class << o
      V = 5
      def v = V
      p V
    end
    o
  end
end
p Made.mk(1).v, Made.mk(2).v
p Made.const_defined?(:V)
class P
  class << M = Object.new
    def go(x) = join(x)
    private
    def join(v) = v.to_s
  end
end
p P::M.go(3)
begin; P::M.join(1); rescue NoMethodError; p :private; end
__END__
#<Class:#<String:0x>>
[#<Class:#<String:0x>>]
[#<Class:#<String:0x>>]
[:zork]
true
5
[6, 7]
NameError
5
3
nil
nil
private method 'pv' called for #<Object:0x>
false
true
[:V]
1
2
1
2
[:In, :KK]
:hi1
nil
false
5
5
5
5
false
"3"
:private
