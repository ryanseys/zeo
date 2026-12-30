# A clone has a copy of the constants of the original's singleton class; a dup
# of an object does not.
o = Object.new
class << o; CONST = :v; def c = CONST; end
c = o.clone
p c.singleton_class.const_get(:CONST), c.c
class << c; p CONST; end
class << c; p defined?(CONST); CONST2 = 2; end
p o.singleton_class.const_defined?(:CONST2, false), c.singleton_class.constants(false).sort
s = +"a"
class << s; K = 1; end
t = s.clone
p t.singleton_class::K
class A; class << self; Q = :q; def q = Q; end; end
B = A.clone
p B.q, B.singleton_class::Q
class << B; p Q; end
p (begin; o.dup.singleton_class::CONST; rescue NameError => e; e.class; end)
class P; X = 1; private_constant :X; end
p (begin; P.dup::X; rescue NameError => e; e.class; end)
__END__
:v
:v
:v
"constant"
false
[:CONST, :CONST2]
1
:q
:q
:q
NameError
NameError
