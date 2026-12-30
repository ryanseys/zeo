# `private_class_method` reaches subclasses, and its names have to exist.
class A; def self.a = 1; end
class B < A; end
A.private_class_method :a
begin; B.a; puts "ran"; rescue NoMethodError; p $!.message; end
b = B
begin; b.a; puts "ran"; rescue NoMethodError; p $!.message; end
module X; def a = :x; end
class C < A; extend X; end
p C.a
class D < A; def self.a = :d; end
p D.a
class E2 < A; public_class_method :a; end
p E2.a
p((class F < D; private_class_method :a; end; F.a)) rescue p $!.class
p B.respond_to?(:a), C.respond_to?(:a), B.singleton_class.private_method_defined?(:a)
Object.private_class_method :new
begin; B.new; rescue NoMethodError; p $!.message; end
Object.public_class_method :new

# A run-time list of names.
c = Class.new do
  def self.foo = "foo"
  private_class_method :foo
end
begin; c.foo; rescue NoMethodError; p $!.message[0,30]; end
begin; c.send(:private_class_method, :nope); rescue NameError; p $!.message[0,30]; end
begin; Class.new { private_class_method :nope2 }; rescue NameError; p $!.message[0,30]; end
c.public_class_method :foo
p c.foo
c.private_class_method [:foo]
begin; c.foo; rescue NoMethodError; puts "one Array is the list"; end
class Later; def self.m = 1; end
class Later; private_class_method :m; end
class Under < Later; end
begin; Under.m; rescue NoMethodError; p $!.message; end
__END__
"private method 'a' called for class B"
"private method 'a' called for class B"
:x
:d
1
NoMethodError
false
true
true
"private method 'new' called for class B"
"private method 'foo' called fo"
"undefined method 'nope' for cl"
"undefined method 'nope2' for c"
"foo"
one Array is the list
"private method 'm' called for class Under"
