# `_` may be given twice. It reads the first argument, and a bare `super`
# passes each one on.
class A; def m(*a) = a; def m2(a, b) = [a, b]; end
class B < A
  def m(_, _) = super
  def m2(_, _) 
    super
  end
  def m3(_, *_) = _
end
p B.new.m(1, 2), B.new.m2(1, 2), B.new.m3(1,2)
class C < A
  def m(_, _x = 5, *_x, _, **_k) = super
end
p C.new.m(1, 2, 3, 4), C.new.m(1, 2)
p C.instance_method(:m).parameters
p proc { |_, _| _ }.call(7, 8), proc { |_, _| }.parameters
class D < A
  def m(_a = 1, _a = 2, _a = _a.to_i + 7) = super
end
p D.new.m, D.new.m(4), D.new.m(4, 5), D.new.m(4, 5, 6)
p proc { |_, _ = 3| _ }.call(1), proc { |_, _ = 3| _ }.call(1, 2)
__END__
[1, 2]
[1, 2]
1
[1, 2, 3, 4]
[1, 5, 2]
[[:req, :_], [:opt, :_x], [:rest, :_x], [:req, :_], [:keyrest, :_k]]
7
[[:opt, :_], [:opt, :_]]
[9, nil, nil]
[9, nil, nil]
[11, 5, nil]
[4, 5, 6]
3
1
