module M; end
module N; end
module K; end
class A; extend M; end
class B < A; end
A.extend N
A.singleton_class.prepend K
C = Class.new(A)

[A, B, C].each { |c| p [c.is_a?(M), c.is_a?(N), c.is_a?(K), M === c, N === c] }
p B.new.is_a?(M)

# A module a class includes hands over nothing that it extends itself.
module I; extend M; end
class D; include I; end
p D.is_a?(M), I.is_a?(M)

__END__
[true, true, true, true, true]
[true, true, true, true, true]
[true, true, true, true, true]
false
false
true
