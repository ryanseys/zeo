# An `==` that only the run can see still answers `x == nil`.
class Null
end
def null?(x) = x == nil
def some?(x) = x != nil
p null?(Null.new), some?(Null.new)
Null.send(:define_method, "=" * 2) { |o| o.nil? || equal?(o) }
p null?(Null.new), some?(Null.new), null?(nil), null?(1)
one = Object.new
one.define_singleton_method(:"!=") { |_| :odd }
p some?(one), null?(one)
__END__
false
true
true
false
true
false
:odd
false
