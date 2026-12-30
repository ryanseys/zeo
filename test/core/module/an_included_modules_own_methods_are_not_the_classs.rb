# `include M` brings M's instance methods, never its `def self.x`. Every class
# includes Kernel, so `Kernel.puts` is not a public method of each of them.
class Plain; end
def f(c) = c.puts("never")
[Plain, String, Object, Comparable].each do |c|
  begin; f(c); rescue NoMethodError; puts $!.message; end
  begin; c.public_send(:format, "x"); rescue NoMethodError; puts $!.message; end
  p c.respond_to?(:puts)
end
f(Kernel)
begin; Plain.raise "x"; rescue NoMethodError; puts $!.message; end
def top = 1
begin; Plain.top; rescue NoMethodError; puts $!.message; end
p Plain.send(:format, "%d", 3)
class Plain; def self.go = puts("implicit"); def self.go2 = self.puts("self"); end
Plain.go
Plain.go2
module M; def self.x = 1; end
class C; include M; end
M.define_singleton_method(:z) { 3 }
%i[x z].each do |n|
  p C.respond_to?(n), M.respond_to?(n)
  begin; C.public_send(n); rescue NoMethodError; puts $!.message; end
  begin; C.method(n); rescue NameError; puts $!.message; end
end
p C.singleton_methods
p C.method(:puts).owner, Kernel.method(:puts).owner, File.method(:open).owner
p Class.method(:constants).owner
__END__
private method 'puts' called for class Plain
private method 'format' called for class Plain
false
private method 'puts' called for class String
private method 'format' called for class String
false
private method 'puts' called for class Object
private method 'format' called for class Object
false
private method 'puts' called for module Comparable
private method 'format' called for module Comparable
false
never
private method 'raise' called for class Plain
private method 'top' called for class Plain
"3"
implicit
self
false
true
undefined method 'x' for class C
undefined method 'x' for class '#<Class:C>'
false
true
undefined method 'z' for class C
undefined method 'z' for class '#<Class:C>'
[]
Kernel
#<Class:Kernel>
#<Class:IO>
#<Class:Module>
