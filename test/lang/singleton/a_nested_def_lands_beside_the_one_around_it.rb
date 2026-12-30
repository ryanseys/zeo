# A `def` that runs inside a method lands where the `def` around it did:
# on one object, on a singleton class, or on the class.
class N; OBJ = Object.new
 OBJ.instance_eval do
  def create(a = (def arg_m; end)); def body_m; end; end
 end
end
N::OBJ.create
p N::OBJ.singleton_methods.sort, N.method_defined?(:arg_m), N.method_defined?(:body_m)
o = Object.new
def o.mk; def inner = 1; end
o.mk
p o.singleton_methods.sort, Object.private_method_defined?(:inner), Object.method_defined?(:inner)
class B
  class << self
    def ev; eval "def aa;self;end"; aa; end
    def nest; def bb = self; bb; end
  end

end
p B.ev, B.nest, B.singleton_methods.sort
class C
  def ev
    class << self
      eval "def dd;self;end", binding
    end
    dd
  end
end
c = C.new
p c.ev.equal?(c), c.singleton_methods, C.method_defined?(:dd)
__END__
[:arg_m, :body_m, :create]
false
false
[:mk]
false
true
B
B
[:aa, :bb, :ev, :nest]
true
[:dd]
false
