# With no `==` in the program's text, `x == nil` is a test for `nil`.
class Plain
  attr_accessor :v
end
class Blank < BasicObject; end

things = [nil, false, 0, 1.5, "", :s, [], {}, 1..2, 2**70, 1r, 2i, Plain, Plain.new, Blank.new, Struct.new(:a).new(nil), -> {}, /x/]
p things.map { |x| x == nil }
p things.map { |x| x != nil }
p things.map { |x| nil == x }
p things.count { |x| x != nil ? true : false }

chain = Plain.new
chain.v = Plain.new
n = 0
cur = chain
while cur != nil
  n += 1
  cur = cur.v
end
p n, (chain.v.v == nil && !(chain == nil))
__END__
[true, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false]
[false, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true]
[true, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false, false]
17
2
true
