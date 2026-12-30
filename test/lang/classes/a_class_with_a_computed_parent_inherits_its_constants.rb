# `class C < expr`: the class exists only once the line runs, and a bare
# constant in its body is still looked up in the enclosing scopes, then in
# what the class inherits, then at the top level.
def parent_of(x) = x
class Base
  LIMIT = 10
  Inner = Struct.new(:v)
  class Boom < StandardError; end
  def self.const_missing(n) = "missing #{n}"
end
LIMIT2 = :top
module M
  OUTER = :outer
  class C < parent_of(Base)
    OWN = LIMIT + 1
    p LIMIT, OWN, OUTER, LIMIT2
    p [1].map { LIMIT }
    def all = [LIMIT, OWN, OUTER, LIMIT2, Inner.new(3).v, Array.new(1)]
    def boom
      raise Boom, "x"
    rescue Boom => e
      e.class
    end
    def nope = NOPE
    def self.k = LIMIT * 2
    def pat(x) = (case x; when Boom then :b; when Inner then :i; end)
  end
end
c = M::C.new
p c.all, c.boom, c.nope, M::C.k, c.pat(Base::Inner.new(1))
class D < parent_of(Array)
  def x = NOPE
end
begin; D.new.x; rescue NameError => e; puts e.message; p e.name, e.receiver; end
class Base; remove_const(:LIMIT); LIMIT = 11; end
p c.all[0]
__END__
10
11
:outer
:top
[10]
[10, 11, :outer, :top, 3, [nil]]
Base::Boom
"missing NOPE"
20
:i
uninitialized constant D::NOPE
:NOPE
D
11
