# `using` a module that exists only when the program runs, and `using` in a
# block, which covers the rest of the block.
def t(l); r = yield; puts "#{l}: #{r.inspect}"; rescue Exception => e; puts "#{l}: #{e.class}: #{e.message}"; end
class Foo; def foo = "foo"; def bar = "bar(#{foo})"; end
class Sub < Foo; end

refinement = Module.new do
  refine(Foo) { def foo = "refined #{super}"; def fresh = "fresh"; def both = foo + fresh }
end
t(1) { Foo.new.foo }
t(2) { Foo.new.fresh }
Module.new do
  t(3) { Foo.new.foo }
  using refinement
  t(4) { Foo.new.foo }
  t(5) { Sub.new.fresh }
  t(6) { Foo.new.both }
  t(7) { [Foo.new].map(&:fresh) }
  t(8) { Foo.new.send(:fresh) }
  t(9) { Foo.new.bar }
  t(10) { Module.used_modules == [refinement] }
end
t(11) { Foo.new.fresh }
result = Module.new { using refinement }
t(12) { result.class }

t(13) { Module.new { using 3 } }
t(14) { Module.new { using String } }
t(15) { using 3 }
t(16) { Object.new.instance_eval { using refinement } }

# A refinement sees the others of its module, whichever comes first.
pair = Module.new do
  refine(Integer) { def to_text = "int:#{to_s.shout}" }
  refine(String) { def shout = "#{upcase}!" }
end
Module.new { using pair; t(17) { 12.to_text } }

# Included refinements come along, and the module's own go first.
base = Module.new { refine(Foo) { def foo = "base"; def base_only = 1 } }
more = Module.new { include base; refine(Foo) { def foo = "more" } }
Module.new { using more; t(18) { [Foo.new.foo, Foo.new.base_only] } }

# The later `using` wins and one inside a block ends with it.
other = Module.new { refine(Foo) { def foo = "other" } }
Module.new do
  using refinement
  [1].each { using other; t(19) { Foo.new.foo } }
  t(20) { Foo.new.foo }
  using other
  t(21) { Foo.new.foo }
  using refinement
  t(22) { Foo.new.foo }
end

# At the top level, and beside a constant one.
module Named; refine(Foo) { def named = "named" }; end
using Named
t(23) { Foo.new.named }
picked = [refinement, other].last
using picked
t(24) { Foo.new.foo }
t(25) { Foo.new.named }
using Named
t(26) { [Foo.new.foo, Foo.new.named] }
class Foo; def inside = Sub.new.foo; end
t(27) { Foo.new.inside }

class Dsl
  def using(x) = "dsl #{x}"
  def go = using(:it)
end
t(28) { Dsl.new.go }
t(29) { Dsl.new.instance_eval { using :block } }
def late(m) = using(m)
t(30) { late(refinement) }
__END__
1: "foo"
2: NoMethodError: undefined method 'fresh' for an instance of Foo
3: "foo"
4: "refined foo"
5: "fresh"
6: "refined foofresh"
7: ["fresh"]
8: "fresh"
9: "bar(foo)"
10: true
11: NoMethodError: undefined method 'fresh' for an instance of Foo
12: Module
13: TypeError: wrong argument type Integer (expected Module)
14: TypeError: wrong argument type Class (expected Module)
15: TypeError: wrong argument type Integer (expected Module)
16: NoMethodError: undefined method 'using' for an instance of Object
17: "int:12!"
18: ["more", 1]
19: "other"
20: "other"
21: "other"
22: "other"
23: "named"
24: "other"
25: "named"
26: ["other", "named"]
27: "other"
28: "dsl it"
29: "dsl block"
30: RuntimeError: main.using is permitted only at toplevel
