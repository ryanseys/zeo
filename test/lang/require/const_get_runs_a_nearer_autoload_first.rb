# A pending `autoload` holds its constant's place, so a lookup stops at the
# scope that declared it. `const_get` looked for a value first and answered the
# core `Encoding` for `Filters.const_get(:Encoding)`, which is how temple and
# slim find their own `Encoding` filter.

module Filters
  autoload :Encoding, "#{__dir__}/const_get_runs_a_nearer_autoload_first/encoding"
end
p Filters.const_get(:Encoding)

class Parent
  autoload :Comparable, "#{__dir__}/const_get_runs_a_nearer_autoload_first/comparable"
end
class Child < Parent
end
p Child.const_get("Comparable")
p Object.const_get("Child::Comparable")
p Child.const_get(:Encoding)
__END__
encoding.rb
Filters::Encoding
comparable.rb
Parent::Comparable
Parent::Comparable
Encoding
