module CR
  { sql_expr: 1, lit: 2 }.each { |k, v| }
  refine String do
    [:foo, :bar].each do |m|
      define_method(m) { m }
    end
    send :include, Comparable rescue p $!.class
  end
  %w[a b].each do |name|
    refine Array do
      define_method(name) { name }
    end
  end
  x = 5
  refine Integer do
    define_method(:five) { x }
    def six = 6
  end
end
using CR
p "".foo, [].a, 1.five, 1.six
module CR3
  [1].each do
    x = 5
    refine Integer do
      define_method(:five3) { x }
      def six3 = five3 + 1
    end
  end
  refine String do
    def hi = "hi"
  end
end
using CR3
p 1.five3, 1.six3, "".hi
module Q; def zz = 9; end
module C2
  1.times { im = :import_methods
  refine(String) { send im, Q } }
end
using C2
p "".zz, C2.refinements
module A
  refine String do
    include Comparable
  end
rescue => e
  p e.class, e.message
end
module B
  refine String do
    send :include, Comparable
  rescue => e
    p e.class, e.message
  end
  refine String do
    send :prepend, Comparable
  rescue => e
    p e.class, e.message
  end
end
p Refinement.private_instance_methods(false).sort
module D
  k = [Integer, Float]
  refine k.first do
    def w = 4
  end
  refine k.last do
    def w = 1.w
  end
  begin; refine(3) { }; rescue => e; p e.class, e.message; end
  begin; refine(Integer); rescue => e; p e.class, e.message; end
end
using D
p 1.w, 1.0.w
__END__
TypeError
:foo
"a"
5
6
5
6
"hi"
9
[#<refinement:String@C2>]
TypeError
"Refinement#include has been removed"
TypeError
"Refinement#include has been removed"
TypeError
"Refinement#prepend has been removed"
[:import_methods]
TypeError
"wrong argument type Integer (expected Class or Module)"
ArgumentError
"no block given"
4
4
