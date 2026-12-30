# Keywords and Hash arguments given to blocks, procs and lambdas.
def y1 = yield(k: 1)
def y2(h) = yield(**h)
def y3(h) = yield(h)
def y4(*a, **h) = yield(*a, **h)
def t = (yield rescue "#{$!.class}: #{$!.message}")
kw = ->(*a, k: 0, **o) { [a, k, o] }
p y1(&kw), y2({k: 1}, &kw), y3({k: 1}, &kw), y4(1, k: 2, j: 3, &kw), y4({k: 2}, &kw)
p t { y1 { |k:| k } }, t { y3({k: 1}) { |k:| k } }, t { y3({k: 1}) { |a, k: 5| [a, k] } }
p t { y1 { |j: 1| j } }, t { y1 { |k: 5, j: 1| [k, j] } }
p t { proc { |k: 5| k }.call(k: nil) }, t { proc { |k: 5| k }.call(k: false) }
p t { proc { |a:, b:| 1 }.call }, t { proc { |a:, b:| 1 }.call(c: 1) }, t { proc { |a: 1| 1 }.call(c: 1, "d" => 2) }
p t { ->(a:, b:) { 1 }.call }, t { ->(a:) { 1 }.call(c: 1) }
p proc { |a, b, **k| [a, b, k] }.call([1, {x: 9}])
p proc { |a, **k| [a, k] }.call([1, {x: 9}])
p proc { |a, k: 1| [a, k] }.call([1, 2]), proc { |a, k: 1| [a, k] }.call([1, 2], k: 3)
p [[1, {k: 2}]].each_with_index.map { |(a, h), i| [a, h, i] }
p [{k: 1}].map { |k: 0| k }, [{k: 1}].each { |**o| p o }
p [{k: 1}].map { |h, k: 0| [h, k] }
define_singleton_method(:ds) { |a = 0, k: 1| [a, k] }
p ds({k: 2}), ds(k: 2), send(:ds, k: 3), public_send(:ds, {k: 3})
p method(:ds).to_proc.call(k: 4), method(:ds).call({k: 4})
p [[:ds, {k: 9}]].map { |n, h| send(n, **h) }
class E; def each; yield(k: 1); yield({k: 2}); end; include Enumerable; end
p E.new.map { |k: 0| k }, E.new.to_a, E.new.each_entry.to_a
p instance_exec(1, k: 2) { |a, k: 0| [a, k] }, instance_exec(1, {k: 2}) { |a, k: 0| [a, k] }
Fiber.new { |a, k: 0| p [a, k] }.resume(1, k: 5)
Thread.new(1, k: 5) { |a, k: 0| p [a, k] }.join
p Class.new { define_method(:initialize) { |k: 0| @k = k } ; attr_reader :k }.new(k: 7).k
S1 = Struct.new(:a, :b); p S1.new(a: 1, b: 2), S1.new({a: 1})
def en(a, k: 0) = block_given? ? yield([a, k]) : enum_for(:en, a, k: k)
p en(1, k: 2).to_a
c = ->(a, k: 0) { [a, k] }.curry
p c.(1), (kw >> ->(x) { x }).call(k: 3), (kw << ->(x) { x }).call({k: 3})
o = Object.new
def o.method_missing(n, *a, **k, &b) = [n, a, k]
def o.respond_to_missing?(*) = true
p o.foo({a: 1}), o.foo(a: 1), o.method(:bar).call(a: 1)
p t { def o.zz(a) = a; o.zz(1, k: 1) }
__END__
[[], 1, {}]
[[], 1, {}]
[[{k: 1}], 0, {}]
[[1], 2, {j: 3}]
[[{k: 2}], 0, {}]
1
"ArgumentError: missing keyword: :k"
[{k: 1}, 5]
"ArgumentError: unknown keyword: :k"
[1, 1]
nil
false
"ArgumentError: missing keywords: :a, :b"
"ArgumentError: missing keywords: :a, :b"
"ArgumentError: unknown keywords: :c, \"d\""
"ArgumentError: missing keywords: :a, :b"
"ArgumentError: missing keyword: :a"
[1, {x: 9}, {}]
[[1, {x: 9}], {}]
[[1, 2], 1]
[[1, 2], 3]
[[1, {k: 2}, 0]]
{}
[0]
[{k: 1}]
[[{k: 1}, 0]]
[{k: 2}, 1]
[0, 2]
[0, 3]
[{k: 3}, 1]
[0, 4]
[{k: 4}, 1]
[[0, 9]]
[0, 0]
[{k: 1}, {k: 2}]
[{k: 1}, {k: 2}]
[1, 2]
[1, 0]
[1, 5]
[1, 5]
7
#<struct S1 a=1, b=2>
#<struct S1 a={a: 1}, b=nil>
[[1, 2]]
[1, 0]
[[], 3, {}]
[[{k: 3}], 0, {}]
[:foo, [{a: 1}], {}]
[:foo, [], {a: 1}]
[:bar, [], {a: 1}]
"ArgumentError: wrong number of arguments (given 2, expected 1)"
