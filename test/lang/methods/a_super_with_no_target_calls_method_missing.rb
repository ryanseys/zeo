# A `super` that finds nothing asks `method_missing`, whose own `super` still
# reports the missing superclass method.
class M1; def method_missing(n, *a, **k, &b) = [:mm, n, a, k, b&.call]; def respond_to_missing?(*) = true; end
class M2 < M1
  def x(*a) = super
  def y(a, k: 1) = super { 5 }
  def self.method_missing(n, *a) = [:cmm, n, a]
  def self.z(q) = super
end
p M2.new.x(1, 2), M2.new.y(3), M2.z(4)
class M3 < BasicObject; def method_missing(n, *a) = [:bmm, n, a]; def w(a) = super; end
p M3.new.w(1)
class M4; def v = super; end
begin; M4.new.v; rescue NoMethodError => e; p e.message, e.name, e.args; end
class M5; private def method_missing(n, *a) = n == :v ? [:priv, a] : super; def v(b) = super; def u = super; end
p M5.new.v(1)
begin; M5.new.u; rescue NoMethodError => e; p e.message; end
class S1 < String; def method_missing(n, *a) = [:smm, n, a]; def q(a) = super; end
p S1.new.q(3)
o = Object.new
def o.method_missing(n, *a) = [:omm, n, a]
def o.t(a) = super
p o.t(8)
class MA; undef_method :is_a?; end
class MB < MA; def is_a?(x) = super; def method_missing(*) = false; end
p MB.new.is_a?(Hash)
__END__
[:mm, :x, [1, 2], {}, nil]
[:mm, :y, [3], {k: 1}, 5]
[:cmm, :z, [4]]
[:bmm, :w, [1]]
"super: no superclass method 'v' for an instance of M4"
:v
[]
[:priv, [1]]
"super: no superclass method 'u' for an instance of M5"
[:smm, :q, [3]]
[:omm, :t, [8]]
false
