# Which Hash of a call is keywords: the one written as keywords, and one a
# `ruby2_keywords` method collected. A Hash given as an argument never is.
def m(*a, **kw) = [a, kw]
def r(*a) = a
def no; [yield] ; end
def t = (yield rescue "#{$!.class}: #{$!.message}")
h = {}
p m(*[{}]), m({}), m(h), m(**h), m({}, **h)
p r(*[{}], **h), r({}, **{})
p t { m(1, true => 1) }
def q() = :q
p t { q(true => 1) }
p t { q("a" => 1, b: 2) }
def k(a:, b:, c:) = 1
p t { k }
p t { k(d: 1) }
def k1(a:) = 1
p t { k1(b: 1) }
p t { k1(b: 1, c: 2) }
def ky(*args); yield(*args); end
def yy; yield(**{}); end
p yy { |*a| a }
def fw(...) = m(...)
p fw({}), fw(1, {}), fw({}, a: 1), fw({}, **h)
def d1(*a, **k) = m(*a, **k)
p d1({}), d1({}, a: 1)
class P; def z(*a, **k) = [a, k]; def zs(*a, **k) = [a, k]; end
class Q < P; def z(*a, **k) = super; ruby2_keywords def zs(*a) = super(*a); end
p Q.new.z({}), Q.new.zs({}), Q.new.zs({}, b: 1), Q.new.zs(b: 1)
ruby2_keywords def rk(*a) = m(*a)
p rk({}), rk(a: 1), rk({a: 1})
ruby2_keywords def mark(*a) = a
x = mark(a: 1).last
p Hash.ruby2_keywords_hash?(x)
def same(o) = Hash.ruby2_keywords_hash?(o)
p same(x), same({a: 1})
def yk(*a) = yield(*a)
p yk({}) { |*a, **k| [a, k] }
p proc { |*a, **k| [a, k] }.call({}), ->(*a, **k) { [a, k] }.call({})
__END__
[[{}], {}]
[[{}], {}]
[[{}], {}]
[[], {}]
[[{}], {}]
[{}]
[{}]
[[1], {true => 1}]
"ArgumentError: wrong number of arguments (given 1, expected 0)"
"ArgumentError: wrong number of arguments (given 1, expected 0)"
"ArgumentError: missing keywords: :a, :b, :c"
"ArgumentError: missing keywords: :a, :b, :c"
"ArgumentError: missing keyword: :a"
"ArgumentError: missing keyword: :a"
[]
[[{}], {}]
[[1, {}], {}]
[[{}], {a: 1}]
[[{}], {}]
[[{}], {}]
[[{}], {a: 1}]
[[{}], {}]
[[{}], {}]
[[{}], {b: 1}]
[[], {b: 1}]
[[{}], {}]
[[], {a: 1}]
[[{a: 1}], {}]
true
true
false
[[{}], {}]
[[{}], {}]
[[{}], {}]
