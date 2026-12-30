# `extend` puts the module itself in front of the object's class, so a method
# the module gains, changes or loses later shows on the object as well. What the
# object defines itself stays in front.
module M2; def a = 1; end
o = Object.new.extend(M2); s = "str".dup.extend(M2)
class K; extend M2; end
J = Class.new.extend(M2)
class L; def self.a = :own; def self.late = :own; extend M2; end
M2.define_method(:a) { 2 }
p o.a, s.a, K.a, J.a, L.a
M2.define_method(:late) { [2, self.class] }
p L.late
p((o.late rescue 0), (s.late rescue 0), (K.late rescue 0), (J.late rescue 0))
module M2; def a = 3; def late2 = 4; private def pl = 5; end
p o.a, s.a, K.a, J.a, L.a
p((o.late2 rescue 0), (s.late2 rescue 0), (K.late2 rescue 0), (J.late2 rescue 0))
p((o.pl rescue 0), (s.pl rescue 0), (K.pl rescue 0), (J.pl rescue 0))
p o.send(:pl), K.send(:pl)
module N; def a = :n; end
module W; include M2; end
o.extend(N); w = Object.new.extend(W)
M2.define_method(:a) { 6 }; M2.define_method(:l3) { 7 }
p o.a, o.l3, (w.l3 rescue 0), w.a
p o.singleton_methods.sort - [:late, :late2], o.method(:l3).owner
class << o; def l4 = :mine; end
M2.define_method(:l4) { 8 }
p o.l4, w.l4
M2.send(:remove_method, :l3)
p((o.l3 rescue :gone), (w.l3 rescue :gone), (K.l3 rescue :gone))
o.extend(Module.new { define_method(:l4) { [:x, super()] } })
p o.l4
__END__
2
2
2
2
:own
:own
[2, Object]
[2, String]
[2, Class]
[2, Class]
3
3
3
3
:own
4
4
4
4
0
0
0
0
5
5
:n
7
7
6
[:a, :l3]
M2
:mine
8
:gone
:gone
:gone
:mine
