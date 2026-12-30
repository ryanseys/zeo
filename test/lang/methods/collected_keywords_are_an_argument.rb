# Keywords a method or a block takes as an ordinary argument stay one when it
# is passed on, unless a `ruby2_keywords` method collected them.
def m(*a, **kw) = [a, kw]
def r(*a) = a
def o(h) = h
def op(h = {}) = h
S = :send
p m(r(k: 1).last), m(o(k: 1)), m(op(k: 1))
p m(send(S == 1 ? :x : :r, k: 1).last), m(send(:o, k: 1)), m(__send__([:op][0], k: 1))
p m(proc { |x| x }.call(k: 1)), m(->(x) { x }.call(k: 1)), m(->(*x) { x }.call(k: 1).last)
p m([].push(k: 1)[0])
def y = yield(k: 1)
p m(y { |x| x }), m(y { |*x| x }.last)
h = {k: 1}
p m(o(**h)), m(r(**h).last)
o1 = Object.new
def o1.method_missing(n, *a) = a
p m(o1.foo(k: 1).last), m(o1.foo(**h).last)
class C; attr_reader :a; def initialize(*a) = @a = a; end
p m(C.new(k: 1).a.last), m(C.new(**h).a.last)
class R; attr_reader :a; ruby2_keywords def initialize(*a) = @a = a; end
c = R.new(1, k: 1)
p Hash.ruby2_keywords_hash?(c.a.last), m(*c.a), m(c.a.last), m(*c.a, 1), m(0, *c.a)
p r(*c.a), Hash.ruby2_keywords_hash?(r(*c.a).last)
p m(*[1, {k: 1}])
p m(*[1, Hash.ruby2_keywords_hash({k: 1})])
f = Hash.ruby2_keywords_hash({k: 1})
p Hash.ruby2_keywords_hash?(f), Hash.ruby2_keywords_hash?(f.dup), Hash.ruby2_keywords_hash?({}.merge(f))
def yy(*a) = yield(*a)
p yy(1, f) { |*a, **k| [a, k] }
p ->(*a, **k) { [a, k] }.call(*[1, f]), ->(*a, **k) { [a, k] }.(1, f)
p m(*[f]).last.equal?(f)
class D
  define_method(:dm) { |*a| a }
  ruby2_keywords :dm
end
p m(*D.new.dm(1, k: 2)), Hash.ruby2_keywords_hash?(D.new.dm(k: 2).last), Hash.ruby2_keywords_hash?(D.new.dm({k: 2}).last)
class SP; def z(*a, **k) = [a, k]; end
class SQ < SP; def z(*a) = super(*a); end
p SQ.new.z(1, f), SQ.new.z(1, k: 2)
class SR < SP; ruby2_keywords def z(*a) = super; end
p SR.new.z(1, k: 2), SR.new.z(1, {k: 2})
__END__
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
[[{k: 1}], {}]
true
[[1], {k: 1}]
[[{k: 1}], {}]
[[1, {k: 1}, 1], {}]
[[0, 1], {k: 1}]
[1, {k: 1}]
false
[[1, {k: 1}], {}]
[[1], {k: 1}]
true
false
false
[[1], {k: 1}]
[[1], {k: 1}]
[[1, {k: 1}], {}]
false
[[1], {k: 2}]
true
false
[[1], {k: 1}]
[[1, {k: 2}], {}]
[[1], {k: 2}]
[[1, {k: 2}], {}]
