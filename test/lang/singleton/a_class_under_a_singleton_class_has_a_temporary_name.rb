# A class under an object's singleton class has a temporary name until a
# constant elsewhere names it.
def rn(s) = s.gsub(/0x\h+/, "0x")
o = Object.new
class << o
  class Inn; class Deep; end; end
  puts rn(Inn.name), rn(Inn::Deep.name)
  S = Class.new
  puts rn(S.name)
end
s = o.singleton_class
k = s.const_get(:Inn)
Y = k
p Y, k::Deep
s.const_set(:Z, Class.new); puts rn(s::Z.name)
__END__
#<Class:0x>::Inn
#<Class:0x>::Inn::Deep
#<Class:0x>::S
Y
Y::Deep
#<Class:0x>::Z
