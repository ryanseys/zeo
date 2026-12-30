# `&:name`, `instance_method` and `Module.used_modules` all look at the
# refinements active where they are written.
module E; end
module A; refine(String) { def a = 1 }; refine(Array) { def a = 1 }; end
module B; refine(String) { def b = 1 }; end
using A
p Module.used_modules, Module.used_refinements
using E
using B
p Module.used_modules, Module.used_refinements
using A
p Module.used_modules, Module.used_refinements
class String; def zz = 1; end
um = String.instance_method(:b)
p um, um.owner, um.name, um.bind_call("x"), um.bind("x").call
p((um.bind(1) rescue $!))
p String.public_instance_method(:b) rescue p $!
p String.method_defined?(:b), String.instance_methods(false).include?(:b)
p Array.instance_method(:b) rescue p $!
m = "s".method(:b); p m, m.unbind, m.receiver
class K; def self.x = Module.used_modules; end
p K.x
def each_two; yield 1; yield 2; end
module C; refine(Integer) { def triple(n = 1) = self * 3 * n }; end
using C
p [1, 2].map(&:triple)
name = :triple
p [1, 2].map(&name)
p [1, 2].each_with_index.map(&:triple)
pr = proc { |&b| b }.call(&:triple)
p pr.lambda?, pr.arity, pr.call(5)
p [1, 2].map(&nil).class
p [[1, 2]].map(&:first)
class P; def initialize(&b) = @b = b; def go = @b.call(7); end
class Q < P; def initialize = super(&:triple); end
p Q.new.go
p((each_two(&:nope) rescue $!.message))
__END__
[A]
[#<refinement:String@A>, #<refinement:Array@A>]
[B, A]
[#<refinement:String@B>, #<refinement:String@A>, #<refinement:Array@A>]
[B, A]
[#<refinement:String@B>, #<refinement:String@A>, #<refinement:Array@A>]
#<UnboundMethod: #<refinement:String@B>#b() lang/refinements/reflection_and_symbol_blocks_see_refinements.rb:5>
#<refinement:String@B>
:b
1
1
#<TypeError: bind argument must be an instance of String>
#<UnboundMethod: #<refinement:String@B>#b() lang/refinements/reflection_and_symbol_blocks_see_refinements.rb:5>
true
true
#<NameError: undefined method 'b' for class 'Array'>
#<Method: String(#<refinement:String@B>)#b() lang/refinements/reflection_and_symbol_blocks_see_refinements.rb:5>
#<UnboundMethod: #<refinement:String@B>#b() lang/refinements/reflection_and_symbol_blocks_see_refinements.rb:5>
"s"
[B, A]
[3, 6]
[3, 6]
[0, 6]
true
-2
15
Enumerator
[1]
21
"undefined method 'nope' for an instance of Integer"
