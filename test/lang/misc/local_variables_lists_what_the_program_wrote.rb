# `local_variables` and `Binding` report the names a program wrote, and none
# that zeo keeps for itself.
def a((x, y), _, _, *, **, &) = [local_variables, method(:a).parameters]
def b(...) = [local_variables, method(:b).parameters]
p a([1,2],3,4), b
_x, _x = 1, 2
p local_variables
def m(_, _) = binding.local_variables
p m(1,2)
pr = proc { |_, (_, z), _q, _q| [_, z, _q, local_variables] }
p pr.call(1, [2, 3], 4, 5), pr.parameters
$x = 0
o = Struct.new(:v).new(1); o.v += 1; o&.v ||= 3
h = {a: 1}; h[:a] += 1
p local_variables
/(?<nm>a)/ =~ "a"; p local_variables
for q in [1]; end
case [1, [2]]; in [a1, [b1]]; end
p binding.local_variables
p proc { it; binding.local_variables }.call(1)
__END__
[[:_, :x, :y], [[:req], [:req, :_], [:req, :_], [:rest, :*], [:keyrest, :**], [:block, :&]]]
[[], [[:rest, :*], [:keyrest, :**], [:block, :&]]]
[:_x, :pr, :o, :h, :nm, :q, :a1, :b1]
[:_]
[2, 3, 4, [:_, :_q, :z, :_x, :pr, :o, :h, :nm, :q, :a1, :b1]]
[[:opt, :_], [:opt], [:opt, :_q], [:opt, :_q]]
[:_x, :pr, :o, :h, :nm, :q, :a1, :b1]
[:_x, :pr, :o, :h, :nm, :q, :a1, :b1]
[:_x, :pr, :o, :h, :nm, :q, :a1, :b1]
[:_x, :pr, :o, :h, :nm, :q, :a1, :b1]
