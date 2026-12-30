# An `inherited` hook gives every subclass its own `NT` before the subclass's
# body runs, so `class Cap < NT` in that body names the new one.
class Node; def hi = :node; end
def DelegateLike(k) = Class.new(k) { def del = :del }
class Tr
  class NT < DelegateLike(Node)
    KINDS = [1, 2]
    def self.register(x) = (@r ||= []) << x
    def kinds = KINDS
  end
  def self.inherited(sub)
    super
    nt = Class.new(self::NT)
    sub.const_set(:NT, nt)
  end
  def self.nt = self::NT
end
class Co < Tr
  class Cap < NT
    register :cap
    def go = [hi, del, kinds, KINDS.size]
  end
  class Two < NT; def z = 2; end
end
p Co::Cap.new.go, Co::Cap.superclass == Co::NT, Co::Cap.superclass == Tr::NT, Co::Two.new.z, Co.nt == Co::NT
p Co::Cap, Co::NT, Co::Cap.name
__END__
[:node, :del, [1, 2], 2]
true
false
2
true
Co::Cap
Co::NT
"Co::Cap"
