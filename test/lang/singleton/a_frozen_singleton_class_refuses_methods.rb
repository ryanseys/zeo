# A frozen object freezes its singleton class, and the error names the object.
# A singleton class makes no instances and no subclasses.
def t; yield; rescue Exception => e; puts "#{e.class}: #{e.message.gsub(/0x\h+/, '0x')}"; end
o = Object.new
s = o.singleton_class
p s.frozen?
t { s.new }
t { s.allocate }
t { Integer.singleton_class.new }
o.freeze
p s.frozen?, o.singleton_class.frozen?
t { s.define_method(:x) {} }
t { class << o; def y; end; end }
t { class << o; attr_reader :z; end }
class K; end
K.freeze
p K.singleton_class.frozen?
t { def K.x; end }
begin; class K; def y; end; end; rescue => e; p e.receiver; end
c = Object.new.singleton_class
c.singleton_class.freeze
p c.frozen?
t { def c.foo; end }
a = Object.new; a.singleton_class.freeze
p a.frozen?
t { def a.foo; end }
t { Class.new(s) }
t { class Z < s; end }
def t; yield; rescue Exception => e; puts "#{e.class}: #{e.message.gsub(/0x\h+/, '0x')}"; end
t { Module.new { freeze; def foo; end } }
t { Class.new { freeze; def foo; end } }
t { obj = Object.new; c = obj.singleton_class; c.singleton_class.freeze; def c.foo; end }
t { c = Class.new.freeze; def c.foo; end }
t { c = Module.new.freeze; def c.foo; end }
t { o = Object.new.freeze; class << o; def foo; end; end }
class K1; end
K1.freeze
t { class K1; def x; end; end }
t { K1.class_eval { def x; end } }
t { K1.define_method(:x) { } }
__END__
false
TypeError: can't create instance of singleton class
TypeError: can't create instance of singleton class
TypeError: can't create instance of singleton class
true
true
FrozenError: can't modify frozen Object: #<Object:0x>
FrozenError: can't modify frozen Object: #<Object:0x>
FrozenError: can't modify frozen Object: #<Object:0x>
true
FrozenError: can't modify frozen Class: K
K
false
FrozenError: can't modify frozen Class: #<Class:#<Object:0x>>
false
FrozenError: can't modify frozen Object: #<Object:0x>
TypeError: can't make subclass of singleton class
TypeError: can't make subclass of singleton class
FrozenError: can't modify frozen Module: #<Module:0x>
FrozenError: can't modify frozen Class: #<Class:0x>
FrozenError: can't modify frozen Class: #<Class:#<Object:0x>>
FrozenError: can't modify frozen Class: #<Class:0x>
FrozenError: can't modify frozen Module: #<Module:0x>
FrozenError: can't modify frozen Object: #<Object:0x>
FrozenError: can't modify frozen Class: K1
FrozenError: can't modify frozen Class: K1
FrozenError: can't modify frozen Class: K1
