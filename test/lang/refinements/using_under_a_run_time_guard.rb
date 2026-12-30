# An `if` nothing can decide at compile time, and a refinement module that is a
# value: `using` runs as the call it is, and activates only if it runs.
R = Module.new { refine(Integer) { def dbl = self * 2 } }
begin; p 1.dbl; rescue NoMethodError => e; puts e.message; end
using R
p 4.dbl
module St; refine Integer do; def tri = self*3; end; end
if ARGV.size == 0
  using St
end
p 4.tri
class K
  if ARGV.size == 0
    using Module.new { refine(Integer) { def quad = self*4 } }
  end
  p 5.quad
  def z = 6.quad
end
p K.new.z
begin; p 1.quad; rescue NoMethodError => e; puts e.message; end
p using(R)
class K2; p using(R); end
if ARGV.size > 0
  using Module.new { refine(Integer) { def tri = 0 } }
end
p 4.tri
__END__
undefined method 'dbl' for an instance of Integer
8
12
20
24
undefined method 'quad' for an instance of Integer
main
K2
12
