# `class << obj` and `def obj.x` need nothing from Kernel, and an undefined
# definition hook is still called.
def t; p yield; rescue Exception => e; puts "#{e.class}: #{e.message.gsub(/0x\h+/,'0x')[0..110]}"; end
class BO < BasicObject; def k = Kernel; def kd = defined?(Kernel); def ok = ::Kernel; end
t { BO.new.ok }
o = BasicObject.new
m = class << o; self; end
p m.class, m.superclass, m.inspect.sub(/0x\h+/,'')
def o.hi = 1
p o.hi
m.class_eval { def tm = :test }
p o.tm
$log = []
b = BasicObject.new
def b.singleton_method_added(n) = $log << n
def b.zz = 1
class << b; def yy = 2; alias xx yy; undef_method :xx; end
p $log
c = Object.new
def c.singleton_method_removed(n) = p([:rm, n])
def c.singleton_method_undefined(n) = p([:un, n])
def c.a = 1
def c.b = 1
class << c; remove_method :a; undef_method :b; end
c.singleton_class.send(:define_method, :q) {}
c.singleton_class.send(:remove_method, :q)
d = Object.new
class << d; undef_method :singleton_method_added; end
t { def d.foo; end }
t { d.define_singleton_method(:bar) {} }
e = Object.new
def e.method_missing(*a) = p(a[0,2])
class << e; undef_method :singleton_method_added; end
def e.foo; end
e.define_singleton_method(:bar) {}
class K0; class << self; undef_method :singleton_method_added; end; end
t { K0.define_singleton_method(:x) {} }
t { class << K0; def yy; end; end }
t { BasicObject.dup }
t { BasicObject.clone }
t { m.attached_object.equal?(o) }
t { Class.new { def initialize(&b) = @b = b.call; attr_reader :b }.new { 42 }.b }
__END__
Kernel
Class
BasicObject
"#<Class:#<BasicObject:>>"
1
:test
[:singleton_method_added, :zz, :yy, :xx]
[:rm, :a]
[:un, :b]
[:rm, :q]
NoMethodError: undefined method 'singleton_method_added' for #<Object:0x>
NoMethodError: undefined method 'singleton_method_added' for #<Object:0x>
[:singleton_method_added, :foo]
[:singleton_method_added, :bar]
NoMethodError: undefined method 'singleton_method_added' for class K0
NoMethodError: undefined method 'singleton_method_added' for class K0
TypeError: can't copy the root class
TypeError: can't copy the root class
true
42
