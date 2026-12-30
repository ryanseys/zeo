# `category:` is a Symbol, or what answers `to_sym` with one.

c = Object.new
def c.to_sym = :deprecated
begin; warn("x", category: c); rescue => e; p e.class, e.message; end
c = Object.new
def c.to_str = (puts "s"; "deprecated")
begin; warn("x", category: c); rescue => e; p e.class, e.message; end
begin; warn("x", category: Object.new); rescue => e; p e.class, e.message; end
__END__
TypeError
"no implicit conversion of Object into Symbol"
TypeError
"no implicit conversion of Object into Symbol"
